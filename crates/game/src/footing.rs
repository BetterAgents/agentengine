//! Contact with the drawn ground. A mesh can contain many disconnected pieces, some of
//! them above the ground even when the lowest point of the whole mesh is in it.
use crate::any::AnyGame;
use crate::geometry::{self, Walls};
use crate::host::{Host, known, whole};
use crate::library::Library;
use crate::stage::{Shell, Stage};
use crate::{Material, Mesh, Sway};
use agentengine_core::{Fault, Result, Vec3};
use agentengine_reflect::{Value, json};
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet, HashMap};

mod tint;

const LIMIT: usize = 500_000;

fn names(world: &World, args: &Value, key: &str) -> Result<BTreeSet<Entity>> {
    let bad = || {
        Fault::new(format!("expected names for `{key}`"))
            .fix(format!("give 1 to 64 entity names or prefixes such as `{key}=[\"stone-*\"]`"))
    };
    let mut selected = BTreeSet::new();
    let list = args[key].as_array().filter(|list| (1..=64).contains(&list.len())).ok_or_else(bad)?;
    for value in list {
        let name = value.as_str().filter(|s| !s.is_empty()).ok_or_else(bad)?;
        let mut matched = false;
        if let Some(prefix) = name.strip_suffix('*') {
            if prefix.is_empty() || prefix.contains('*') {
                return Err(bad());
            }
            for e in world.entities().filter(|&e| world.name(e).is_some_and(|n| n.starts_with(prefix))) {
                matched = true;
                selected.insert(e);
            }
        } else if let Some(e) = world.find(name) {
            selected.insert(e);
            matched = true;
        }
        if !matched {
            return Err(Fault::new(format!("no `{key}` entity matches `{name}`"))
                .fix("read the names in `state world` and use a trailing * only for a common prefix"));
        }
    }
    Ok(selected)
}

#[derive(Default)]
struct Pieces {
    points: Vec<(Vec3, Entity)>,
    at: HashMap<[i64; 3], usize>,
    parents: Vec<usize>,
}

impl Pieces {
    /// Join split attributes along seams, including the edges between adjacent export cells.
    /// Round to a tenth of a millimetre. Separate props that share a vertex count as one piece.
    fn add(&mut self, p: Vec3, owner: Entity) -> Result<usize> {
        if !p.is_finite() {
            return Err(Fault::new("a nonfinite vertex").fix("check the mesh and its world transform"));
        }
        let key = p.to_array().map(|v| (f64::from(v) * 10_000.).round() as i64);
        let slot = self.points.len();
        Ok(*self.at.entry(key).or_insert_with(|| {
            self.points.push((p, owner));
            self.parents.push(slot);
            slot
        }))
    }

    fn root(&mut self, mut n: usize) -> usize {
        while self.parents[n] != n {
            self.parents[n] = self.parents[self.parents[n]];
            n = self.parents[n];
        }
        n
    }

    fn include(&mut self, shell: &Shell, owner: Entity) -> Result<()> {
        let points = &shell.points;
        let indices = &shell.surface.indices;
        let count = if indices.is_empty() { points.len() } else { indices.len() };
        let mut remap = vec![usize::MAX; points.len()];
        let mut face = [0; 3];
        for i in 0..count {
            let j = if indices.is_empty() { i } else { indices[i] as usize };
            let vertex = remap
                .get_mut(j)
                .ok_or_else(|| Fault::new(format!("missing vertex {j}")).fix("check the indices of this model"))?;
            if *vertex == usize::MAX {
                *vertex = self.add(shell.place * points[j], owner)?;
            }
            face[i % 3] = self.root(*vertex);
            if i % 3 == 2 {
                let first = face[0].min(face[1]).min(face[2]);
                for id in face {
                    self.parents[id] = first;
                }
            }
        }
        Ok(())
    }

    fn gather(stage: &Stage, world: &World, library: &Library, pieces: &BTreeSet<Entity>) -> Result<Self> {
        let mut found = BTreeSet::new();
        let mut result = Self::default();
        let mut remaining = LIMIT;
        let materials = library.materials();
        for shell in stage.surfaces() {
            let owner = stage.items[shell.owner].entity;
            if !pieces.contains(&owner) {
                continue;
            }
            let label = world.label(owner);
            let mesh = world.get::<Mesh>(owner);
            if shell.glass
                || !crate::made::has_mesh(world, owner)
                || crate::scenery::is_mover(world, owner)
                || world.has::<Sway>(owner)
                || world.get::<Material>(owner).is_some_and(|m| materials.whole(m).cut > 0.)
            {
                return Err(Fault::new(format!("`{label}` needs a still, solid surface for footing"))
                    .fix("choose opaque meshes without animation, sway or a cutout"));
            }
            if found.insert(owner)
                && let Some(Mesh::Model { file, .. }) = mesh
                && file != "mannequin"
            {
                library.find::<agentengine_assets::Model>(file)?;
            }
            remaining = remaining.checked_sub(shell.points.len()).ok_or_else(|| {
                Fault::new(format!("more than {LIMIT} source vertices at `{label}`"))
                    .fix("check fewer pieces at a time")
            })?;
            result.include(&shell, owner).map_err(|error| error.at(label, 0))?;
        }
        if let Some(id) = pieces.difference(&found).next() {
            return Err(Fault::new(format!("no visible mesh for `{}`", world.label(*id)))
                .fix("name the visible entity with the mesh, including any child name"));
        }
        Ok(result)
    }
}

struct Piece {
    low: f64,
    high: f64,
    at: Vec3,
    owner: Entity,
    missed: usize,
}

impl Pieces {
    fn report(mut self, world: &World, walls: &Walls, reach: f64, tolerance: f64, most: usize) -> Value {
        let mut parts = BTreeMap::new();
        let mut missing = 0;
        for i in 0..self.points.len() {
            let (at, owner) = self.points[i];
            let id = self.root(i);
            let group =
                parts.entry(id).or_insert(Piece { low: f64::INFINITY, high: f64::NEG_INFINITY, owner, at, missed: 0 });
            let from = at + Vec3::UP * reach;
            let Some(hit) = walls.hit(from, -Vec3::UP, reach * 2.) else {
                missing += 1;
                group.missed += 1;
                continue;
            };
            let gap = hit.distance - (f64::from(from.y) - f64::from(at.y));
            if gap < group.low {
                group.low = gap;
                group.owner = owner;
                group.at = at;
            }
            group.high = group.high.max(gap);
        }
        let mut crossing = 0;
        let mut below = 0;
        let mut unknown = 0;
        let mut above = Vec::new();
        for piece in parts.values() {
            if piece.low <= tolerance && piece.high >= -tolerance {
                crossing += 1;
            } else if piece.missed > 0 {
                unknown += 1;
            } else if piece.low > tolerance {
                above.push(piece);
            } else {
                below += 1;
            }
        }
        above.sort_by(|a, b| b.low.total_cmp(&a.low));
        let worst: Vec<_> = above
            .iter()
            .take(most)
            .map(|p| {
                json!({
                    "entity":world.label(p.owner),"at":p.at.to_array(),"gap_m":p.low
                })
            })
            .collect();
        json!({"vertices":self.points.len(),"components":parts.len(),"rays_without_ground":missing,
               "above":above.len(),"below":below,"crossing":crossing,"unknown":unknown,
               "largest_gap_m":above.first().map(|p|p.low),"worst":worst,
               "reach_m":reach,"tolerance_m":tolerance,
               "method":"vertical samples on still mesh vertices, highest named ground within reach"})
    }
}

fn selection(world: &World, args: &Value) -> Result<(BTreeSet<Entity>, BTreeSet<Entity>)> {
    let pieces = names(world, args, "pieces")?;
    let ground = names(world, args, "ground")?;
    if let Some(id) = pieces.intersection(&ground).next() {
        return Err(
            Fault::new(format!("`{}` is both a piece and the ground", world.label(*id))).fix("choose separate meshes")
        );
    }
    Ok((pieces, ground))
}

impl Host<dyn AnyGame> {
    pub(crate) fn footing(&self, args: &Value) -> Result<Value> {
        known(args, "footing", &["pieces", "ground", "reach", "tolerance", "most"])?;
        let world = self
            .session
            .world()
            .ok_or_else(|| Fault::new("no world for footing").fix("return the world from Game::world"))?;
        let (pieces, ground) = selection(world, args)?;
        let number = |key: &str, default: f64| {
            if args[key].is_null() { default } else { args[key].as_f64().unwrap_or(f64::NAN) }
        };
        let reach = number("reach", 1.);
        let tolerance = number("tolerance", 0.002);
        if !(0.001..=100.).contains(&reach) || !(0.0..reach).contains(&tolerance) {
            return Err(Fault::new("invalid vertical range for footing")
                .fix("give reach from 0.001 to 100 metres and tolerance from zero to less than reach"));
        }
        let most = whole(args, "most", 10)?;
        if most > 100 {
            return Err(Fault::new("too many footing examples").fix("set most to a number from 0 to 100"));
        }
        let library = &self.session.base().library;
        let stage = geometry::stage(world, library)?;
        let measured = Pieces::gather(&stage, world, library, &pieces)?;
        let walls = Walls::ground(&stage, world, library, &ground)?;
        Ok(measured.report(world, &walls, reach, tolerance, most as usize))
    }
}
