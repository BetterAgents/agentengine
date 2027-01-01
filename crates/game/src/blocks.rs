//! Ground of blocks that a game digs away and builds up: the component, the block that somebody hits, and what is made of
//! the chunks. Where the blocks lie and which faces are free is in [`land::grid`](agentengine_land::grid).
use crate::library::Library;
use crate::look::{Finish, Material};
use agentengine_core::{Aabb, Color, Fault, Vec3, jobs};
use agentengine_land::grid::{self, Cell, Cells, Face, SIDE, Seen};
use agentengine_reflect::{Component, Reflect, StateHash, closest};
use agentengine_world::{Entity, MeshBuilder, MeshPart, MeshSource, World};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// Ground of blocks that can be dug away and built up while the game runs: a cave, a hill, a wall that breaks.
///
/// ```toml
/// [ground]
/// solid = {}
/// blocks.kinds.stone = { color = "#808890" }
/// blocks.kinds.grass = { color = "#5f9a4a" }
/// blocks.cells = [
///     { at = [-32, -8, -32], size = [64, 8, 64], kind = "stone" },
///     { at = [-32, 0, -32], size = [64, 1, 64], kind = "grass" },
///     { at = [-3, -4, -3], size = [6, 5, 6] },
/// ]
/// ```
///
/// Fields are laid one after the other, and one without `kind` is dug out. `solid = {}` lets everybody stand on it, and
/// walkers find their ways through it. In a step all of [`Cells`] can be called on it, such as `blocks.set([3, 0, 2], "stone")`
/// and `blocks.get([3, 0, 2])`. The ground can be seen and touched as it is now in the same tick, and only the 16 x 16 x 16
/// blocks around a change are made again.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
#[reflect(default)]
pub struct Blocks {
    /// How long the sides of a block are, in metres.
    #[reflect(min = 0.01, max = 1000)]
    pub size: f32,
    /// What each kind of block looks like. One that is not here has the material of `assets/materials` with its name.
    pub kinds: BTreeMap<String, Material>,
    /// Another look for the four sides and the bottom of a kind, such as earth below the grass.
    pub sides: BTreeMap<String, Material>,
    /// Which block lies where. The cell `[0, 0, 0]` begins at the entity and goes to the right, up and back.
    pub cells: Cells,
}

impl Default for Blocks {
    fn default() -> Self {
        Self { size: 1., kinds: BTreeMap::new(), sides: BTreeMap::new(), cells: Cells::default() }
    }
}
impl Deref for Blocks {
    type Target = Cells;
    fn deref(&self) -> &Cells {
        &self.cells
    }
}
impl DerefMut for Blocks {
    fn deref_mut(&mut self) -> &mut Cells {
        &mut self.cells
    }
}

impl Blocks {
    /// The cell around a place that is seen from the entity, in metres.
    pub fn cell_at(&self, place: Vec3) -> Cell {
        (place / f64::from(self.size)).floor().to_array().map(|n| n as i32)
    }
    /// The middle of a cell, seen from the entity.
    pub fn middle(&self, cell: Cell) -> Vec3 {
        (Vec3::from(cell.map(|n| n as f32)) + Vec3::splat(0.5)) * f64::from(self.size)
    }

    /// All blocks that have their middle in a ball in the world, each with its entity.
    pub fn around(world: &World, at: Vec3, radius: f32) -> Vec<(Entity, Cell)> {
        let mut found = Vec::new();
        for (entity, blocks) in world.all::<Blocks>() {
            let place = world.global(entity);
            let back = place.affine_inverse();
            // Ground that is scaled by another number along each side sees the ball as an egg. This one is around it.
            let rows = back.basis.rows;
            let most = rows.map(|row| rows.iter().map(|other| row.dot(*other).abs()).sum::<f64>()).into_iter();
            let wide = f64::from(radius) * most.fold(0., f64::max).sqrt() / f64::from(blocks.size);
            let near = blocks.in_ball(back * at / f64::from(blocks.size), (wide * 1.0001) as f32);
            let near = near.filter(|(cell, _)| (place * blocks.middle(*cell) - at).length() <= f64::from(radius));
            found.extend(near.map(|(cell, _)| (entity, cell)));
        }
        found
    }

    /// Take away all blocks that have their middle in a ball in the world, of whichever entity. Answers with the place and the
    /// kind of each.
    pub fn blast(world: &mut World, at: Vec3, radius: f32) -> Vec<(Vec3, String)> {
        let mut gone = Vec::new();
        // Who only changes what has to change leaves all others alone.
        for (entity, cell) in Self::around(world, at, radius) {
            let place = world.global(entity);
            let Some(blocks) = world.get_mut::<Blocks>(entity) else { continue };
            let middle = place * blocks.middle(cell);
            gone.extend(blocks.clear(cell).map(|kind| (middle, kind)));
        }
        gone
    }

    /// The look of a kind. One that nobody knows is like a material that is not there, so it is drawn pink.
    pub(crate) fn look(&self, kind: &str, seen: Seen) -> Cow<'_, Material> {
        let side = self.sides.get(kind).filter(|_| seen == Seen::Side);
        side.or_else(|| self.kinds.get(kind)).map_or_else(|| Cow::Owned(Material::like(kind)), Cow::Borrowed)
    }
    /// The look of a part of a chunk.
    pub(crate) fn look_of(&self, part: &BlockPart) -> Cow<'_, Material> {
        let look = self.look(&part.kind, part.seen);
        if part.colored { Cow::Owned(Material { color: Color::WHITE, ..look.into_owned() }) } else { look }
    }
    /// All but the cells.
    pub(crate) fn looks(&self) -> Self {
        Self { size: self.size, kinds: self.kinds.clone(), sides: self.sides.clone(), cells: Cells::default() }
    }
}

/// Kinds that nobody knows: a slip in a scene, or a save from before the game gave one up. The blocks are there and solid, but
/// pink.
pub(crate) fn problems(world: &World, library: &Library) -> Vec<Fault> {
    let mut faults = Vec::new();
    for (entity, blocks) in world.all::<Blocks>() {
        let files = library.materials();
        // Also what lies deep in the ground, where nobody has seen it yet.
        for kind in blocks.cells.names() {
            if blocks.kinds.contains_key(kind) || files.names().any(|name| name == kind) {
                continue;
            }
            let cause =
                format!("`{}`/blocks/kinds has no look for the blocks `{kind}`, so they are pink", world.label(entity));
            let near = closest(kind, blocks.kinds.keys().chain(files.names()).map(String::as_str));
            let fix = format!(
                "{near} `blocks.kinds.{kind} = {{ color = \"#808080\" }}` or assets/materials/{kind}.toml gives them one"
            );
            faults.push(Fault::new(cause).fix(fix.trim_start()));
        }
        for kind in blocks.sides.keys() {
            let laid = blocks.cells.names();
            if blocks.kinds.contains_key(kind) || laid.contains(&**kind) || files.names().any(|name| name == kind) {
                continue;
            }
            let cause = format!("`{}`/blocks/sides names `{kind}`, and there is no such kind", world.label(entity));
            let near = closest(kind, blocks.kinds.keys().map(String::as_str).chain(laid));
            faults.push(Fault::new(cause).fix(format!("{near} `sides` takes the same names as `kinds`").trim_start()));
        }
    }
    faults
}

/// Only whoever wants all of it at once asks here. The engine makes the chunks one by one.
impl MeshSource for Blocks {
    fn mesh(&self, mesh: &mut MeshBuilder) {
        for chunk in self.cells.places() {
            for ((kind, _), faces) in &self.cells.faces(chunk).parts {
                mesh.material(kind);
                for face in faces {
                    let [a, b, c, d] = face.corners().map(|at| point(chunk, at, self.size));
                    mesh.quad(a, b, c, d);
                }
            }
        }
    }
}

fn point(chunk: Cell, at: Cell, size: f32) -> Vec3 {
    // Far from the entity a sum of two small numbers is more exact than one large one.
    let whole = [0, 1, 2].map(|i| (i64::from(chunk[i]) * i64::from(SIDE) + i64::from(at[i])) as f32);
    Vec3::from(whole) * f64::from(size)
}

/// One block of the ground, and the side of it that somebody hit. Keep it in the state if digging takes time, and dig when
/// it is still the same one.
///
/// ```
/// # use agentengine_game::{prelude::*, Block};
/// # fn act(world: &mut World, physics: &Physics, eye: Vec3, look: Vec3) -> Option<()> {
/// let hit = physics.ray(eye, look, 5., &Filter::all())?;
/// let block = Block::hit(world, &hit)?;
/// let kind = block.dig(world)?; // such as "stone"
/// # Some(()) }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Reflect)]
pub struct Block {
    pub entity: Entity,
    pub cell: Cell,
    /// The way from it to the cell in front of the side that was hit, such as `[0, 1, 0]` for its top.
    pub side: Cell,
}

impl Block {
    /// The block that a ray or a cast has hit. `None` if that was no block, or it is gone since.
    #[cfg(feature = "physics")]
    pub fn hit(world: &World, hit: &crate::physics::Hit) -> Option<Self> {
        Self::at(world, hit.entity, hit.point, hit.normal)
    }
    /// The block of an entity at a place on its surface, which looks to `normal` there. Both are in the world.
    pub fn at(world: &World, entity: Entity, point: Vec3, normal: Vec3) -> Option<Self> {
        let blocks = world.get::<Blocks>(entity)?;
        let back = world.global(entity).affine_inverse();
        let point = back * point / f64::from(blocks.size);
        let normal = (back.basis * normal).to_array();
        let axis = (0..3).reduce(|best, i| if normal[i].abs() > normal[best].abs() { i } else { best })?;
        let mut side = [0; 3];
        side[axis] = if normal[axis] < 0. { -1 } else { 1 };
        let own = point.to_array();
        if !point.is_finite() || normal[axis] == 0. {
            return None;
        }
        // The point lies on the side, and so exactly between two cells.
        let mut cell = own.map(|n| n.floor() as i32);
        cell[axis] = own[axis].round() as i32 - i32::from(side[axis] > 0);
        // At an edge it can be just beside the block.
        let near = |i: usize| {
            let other = if own[i] - own[i].floor() < 0.5 { -1 } else { 1 };
            if i != axis && (own[i] - own[i].round()).abs() < 0.01 { vec![0, other] } else { vec![0] }
        };
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let all = near(a).into_iter().flat_map(|i| near(b).into_iter().map(move |j| (i, j)));
        let all = all.map(|(i, j)| {
            let mut one = cell;
            (one[a], one[b]) = (one[a].saturating_add(i), one[b].saturating_add(j));
            one
        });
        let all: Vec<_> = all.map(|cell| Self { entity, cell, side }).collect();
        let is_block = |cell: Cell| blocks.get(cell).is_some();
        // At the foot of a wall the one below the wall is as near, and its side is hidden.
        let open = all.iter().find(|one| is_block(one.cell) && !is_block(one.beside()));
        open.or_else(|| all.iter().find(|one| is_block(one.cell))).copied()
    }
    /// What kind it is. `None` if it is gone.
    pub fn kind(self, world: &World) -> Option<&str> {
        world.get::<Blocks>(self.entity)?.cells.get(self.cell)
    }
    /// Take it away. Answers with its kind, and with `None` if it was gone already.
    pub fn dig(self, world: &mut World) -> Option<String> {
        self.kind(world)?;
        world.get_mut::<Blocks>(self.entity)?.clear(self.cell)
    }
    /// Lay a block onto the side that was hit. `false` if there is one.
    pub fn build(self, world: &mut World, kind: &str) -> bool {
        let cell = self.beside();
        if world.get::<Blocks>(self.entity).is_none_or(|blocks| blocks.get(cell).is_some()) {
            return false;
        }
        world.get_mut::<Blocks>(self.entity).expect("it was just there").set(cell, kind);
        true
    }
    /// The cell in front of the side that was hit.
    pub fn beside(self) -> Cell {
        [0, 1, 2].map(|i| self.cell[i].saturating_add(self.side[i]))
    }
    /// The middle of a cell of the same entity in the world, such as its own or the one [`beside`](Self::beside), and how
    /// long a side is there: the shortest, if the ground has another scale along each.
    pub fn place(self, world: &World, cell: Cell) -> Option<(Vec3, f32)> {
        let blocks = world.get::<Blocks>(self.entity)?;
        let place = world.global(self.entity);
        let along = [Vec3::RIGHT, Vec3::UP, Vec3::BACK].map(|axis| (place.basis * axis).length());
        let side = along.into_iter().fold(f64::INFINITY, f64::min) * f64::from(blocks.size);
        Some((place * blocks.middle(cell), side as f32))
    }
}

/// What looks the same in a chunk, so that it is drawn at once.
pub(crate) struct BlockPart {
    /// One of its kinds stands for all.
    pub kind: String,
    pub seen: Seen,
    /// The corners have the color, and the look has none.
    pub colored: bool,
    pub mesh: MeshPart,
}

type Side = (String, Seen);

/// Which sides of which kinds go together: those with the same look, and those that only have other colors.
#[derive(Default)]
struct Palette {
    /// Those that go with others: who stands for them, and the color for the corners if not all have the same one.
    shared: BTreeMap<Side, (Side, Option<Color>)>,
    hash: u64,
}

impl Palette {
    fn new(blocks: &Blocks) -> Self {
        let tops = blocks.kinds.iter().map(|(kind, look)| ((kind.clone(), Seen::Top), look));
        let sides = blocks.sides.iter().map(|(kind, look)| ((kind.clone(), Seen::Side), look));
        let mut groups: Vec<(Material, Vec<(Side, Color)>)> = Vec::new();
        for (side, look) in tops.chain(sides) {
            // Others have another use for the color of a corner, or none.
            let plain = look.like.is_none()
                && look.shader.is_none()
                && look.over.is_none()
                && look.finish == Finish::Lit
                && look.cut == 0.
                // A corner holds a color with its alpha in four bytes.
                && look.color.a == 1.
                && [look.color.r, look.color.g, look.color.b].iter().all(|part| (0. ..=1.).contains(part));
            let base = Material { color: if plain { Color::WHITE } else { look.color }, ..look.clone() };
            let own = (side, look.color);
            match groups.iter_mut().find(|(known, _)| *known == base) {
                Some((_, all)) => all.push(own),
                None => groups.push((base, vec![own])),
            }
        }
        let (mut shared, mut hash) = (BTreeMap::new(), StateHash::new());
        for (_, all) in groups.into_iter().filter(|(_, all)| all.len() > 1) {
            let (first, color) = all[0].clone();
            let colored = all.iter().any(|(_, other)| *other != color);
            for (side, color) in all {
                let color = colored.then_some(color);
                for (kind, seen) in [&side, &first] {
                    kind.hash_state(&mut hash);
                    hash.word(*seen as u64);
                }
                color.hash_state(&mut hash);
                shared.insert(side, (first.clone(), color));
            }
        }
        // Whether the sides are others than the top.
        blocks.sides.keys().for_each(|kind| kind.hash_state(&mut hash));
        Self { shared, hash: hash.finish() }
    }
    fn of(&self, blocks: &Blocks, (kind, seen): Side) -> (Side, Option<Color>) {
        let seen = if blocks.sides.contains_key(&kind) { seen } else { Seen::Top };
        let side = (kind, seen);
        self.shared.get(&side).cloned().unwrap_or((side, None))
    }
}

/// What can be seen and touched of a chunk.
pub(crate) struct Chunk {
    /// Stands for all that is drawn of it.
    pub name: Arc<str>,
    pub at: Cell,
    pub parts: Vec<BlockPart>,
    /// The model for the physics, seen from the corner of the chunk. Chunks with one surface share it. `None` without any.
    pub solid: Option<Solid>,
}

pub(crate) struct Solid {
    pub model: String,
    size: f32,
    faces: Vec<Face>,
}

/// Of a model for the physics, and of the key from which a save makes it again.
const SOLID: &str = "blocks:";
/// For six bits of a face.
const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Whether a name of a model, or the key of it, is that of a chunk.
pub(crate) fn is_solid(name: &str) -> bool {
    name.starts_with(SOLID)
}

impl Solid {
    fn new(faces: Vec<Face>, size: f32) -> Option<Self> {
        let mut hash = StateHash::new();
        hash.word(grid::hash(&faces));
        hash.float32(size);
        (!faces.is_empty()).then(|| Self { model: format!("{SOLID}{:016x}", hash.finish()), size, faces })
    }
    /// The name and all that it is made of, as a text. Each face has 23 bits and so takes four letters.
    pub fn key(&self) -> String {
        let mut key = format!("{}:{:08x}:", self.model, self.size.to_bits());
        key.reserve(self.faces.len() * 4);
        for Face(bits) in &self.faces {
            key.extend([18, 12, 6, 0].map(|shift| char::from(LETTERS[(bits >> shift & 63) as usize])));
        }
        key
    }
    pub fn from_key(key: &str) -> Option<Self> {
        let (size, faces) = key.strip_prefix(SOLID)?.split_once(':')?.1.split_once(':')?;
        let size = f32::from_bits(u32::from_str_radix(size, 16).ok()?);
        let (four, rest) = faces.as_bytes().as_chunks::<4>();
        let value = |letter: &u8| LETTERS.iter().position(|own| own == letter).map(|bits| bits as u32);
        let face = |four: &[u8; 4]| {
            let bits = four.iter().try_fold(0, |all, letter| Some(all << 6 | value(letter)?))?;
            Some(Face(bits)).filter(|face| face.is_face())
        };
        let faces: Option<Vec<Face>> = four.iter().map(face).collect();
        faces.filter(|_| rest.is_empty() && size.is_finite() && size > 0.).and_then(|faces| Self::new(faces, size))
    }
    /// Faces that meet share their corners, so that nobody stumbles over an edge between them.
    pub fn triangles(&self) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let mut known = HashMap::new();
        let (mut points, mut triangles) = (Vec::new(), Vec::with_capacity(self.faces.len() * 2));
        for face in &self.faces {
            let [a, b, c, d] = face.corners().map(|at| {
                *known.entry(at).or_insert_with(|| {
                    points.push(point([0; 3], at, self.size));
                    points.len() as u32 - 1
                })
            });
            triangles.extend([[a, b, c], [a, c, d]]);
        }
        (points, triangles)
    }
}

impl Chunk {
    fn new(blocks: &Blocks, palette: &Palette, at: Cell, name: String) -> Self {
        let size = blocks.size;
        let faces = blocks.cells.faces(at);
        let mut parts: BTreeMap<Side, BlockPart> = BTreeMap::new();
        for (side, faces) in faces.parts {
            let (first, color) = palette.of(blocks, side);
            let part = &mut parts
                .entry(first)
                .or_insert_with_key(|(kind, seen)| BlockPart {
                    kind: kind.clone(),
                    seen: *seen,
                    colored: color.is_some(),
                    mesh: MeshPart::default(),
                })
                .mesh;
            for face in faces {
                let first = part.points.len() as u32;
                for corner in face.corners() {
                    part.points.push(point(at, corner, size));
                    part.normals.push(face.normal());
                    part.uv.push(face.uv(at, corner) * f64::from(size));
                }
                part.triangles.extend([[0, 1, 2], [0, 2, 3]].map(|corners: [u32; 3]| corners.map(|i| first + i)));
            }
            part.colors.resize(part.points.len(), color.unwrap_or(Color::WHITE));
        }
        for BlockPart { mesh, .. } in parts.values_mut() {
            let first = Aabb::new(mesh.points[0], Vec3::ZERO);
            mesh.bounds = mesh.points.iter().fold(first, |all, at| all.expand(*at));
        }
        Self { name: name.into(), at, parts: parts.into_values().collect(), solid: Solid::new(faces.solid, size) }
    }
    pub fn corner(&self, size: f32) -> Vec3 {
        point(self.at, [0; 3], size)
    }
}

/// All chunks that were made, in memory only.
#[derive(Default)]
pub(crate) struct Chunks {
    /// By the hash of its blocks, the size of a block and the hash of the palette.
    all: HashMap<(u64, u32, u64), Arc<Chunk>>,
    /// The palette of some looks. Most worlds have one ground.
    last: Option<(Blocks, Palette)>,
}

impl Chunks {
    /// All chunks of some blocks. Those that nobody has made are made on all threads.
    pub fn of(&mut self, blocks: &Blocks) -> Vec<Arc<Chunk>> {
        let size = blocks.size.to_bits();
        if self.last.as_ref().is_none_or(|(known, _)| (&known.kinds, &known.sides) != (&blocks.kinds, &blocks.sides)) {
            self.last = Some((blocks.looks(), Palette::new(blocks)));
        }
        let Self { all: known, last } = self;
        let palette = last.as_ref().map(|(_, palette)| palette).expect("it was just made");
        let key = |hash: u64| (hash, size, palette.hash);
        let all = blocks.cells.surroundings();
        let lacking: Vec<_> = all.iter().filter(|(_, hash)| !known.contains_key(&key(*hash))).collect();
        let make = |(at, hash): &&(Cell, u64)| {
            let name = format!("{SOLID}{hash:016x}{size:08x}{:016x}", palette.hash);
            Arc::new(Chunk::new(blocks, palette, *at, name))
        };
        let made = match &lacking[..] {
            few @ ([] | [_]) => few.iter().map(make).collect(),
            many => jobs::map(many, make),
        };
        known.extend(lacking.iter().zip(made).map(|((_, hash), chunk)| (key(*hash), chunk)));
        all.iter().filter_map(|(_, hash)| known.get(&key(*hash)).cloned()).collect()
    }
    /// Forget those that are in nobody's hands.
    pub fn sweep(&mut self) {
        self.all.retain(|_, chunk| Arc::strong_count(chunk) > 1);
    }
}
