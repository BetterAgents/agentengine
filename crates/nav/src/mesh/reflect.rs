//! A mesh as state. It is saved as what it was built from, and built again when it is read. That gives the same
//! mesh, because a mesh depends on nothing else.
use super::piece::Grid;
use super::stream::{Saved, Stream};
use super::{Link, NavMesh, NavSettings, Piece, plan};
use agentengine_core::{Color, Fault, Vec3};
use agentengine_reflect::{Cost, Kind, Map, Part, Reader, Reflect, Shape, Shapes, StateHash, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

mod file {
    use super::*;
    /// What a mesh is built from.
    #[derive(Reflect)]
    pub struct NavMesh {
        #[reflect(default)]
        pub settings: NavSettings,
        #[reflect(default, memory)]
        pub pieces: BTreeMap<String, Piece>,
        /// Of the pieces that are ground from heights.
        #[reflect(default, memory)]
        pub grounds: BTreeMap<String, Grid>,
        /// The triangles of pieces that have many.
        #[reflect(added, default, memory)]
        pub triangles: BTreeMap<String, String>,
        #[reflect(default)]
        pub links: BTreeMap<String, Link>,
        #[reflect(default, memory)]
        pub version: u64,
        #[reflect(added, default, memory)]
        pub map: Option<Saved>,
        #[reflect(added, default, memory)]
        pub source: Option<String>,
        #[reflect(added, default, memory)]
        pub hidden: BTreeSet<String>,
        #[reflect(added, default, memory)]
        pub costs: BTreeMap<String, f32>,
    }
}

/// A piece without its triangles, which nobody wants to read.
#[derive(Reflect)]
struct PieceView {
    triangles: usize,
    area: String,
    from: Vec3,
    to: Vec3,
}

/// What an agent sees of a mesh.
#[derive(Reflect)]
struct View {
    settings: NavSettings,
    pieces: BTreeMap<String, PieceView>,
    links: BTreeMap<String, Link>,
    version: u64,
    #[reflect(transient)]
    tiles: usize,
    #[reflect(transient)]
    polygons: usize,
    /// Parts that nothing connects, the largest first, in square metres.
    #[reflect(transient)]
    islands: Vec<f32>,
}

impl NavMesh {
    fn settings_now(&self) -> NavSettings {
        let mut settings = self.settings.clone();
        if let Some(stream) = &self.stream {
            settings.areas.extend(stream.costs.clone());
        }
        settings
    }
    fn view(&self) -> View {
        let piece = |piece: &Piece| {
            let (from, to) = piece.bounds().unwrap_or_default();
            PieceView { triangles: piece.triangle_count(), area: piece.area.clone(), from, to }
        };
        let mut sizes: BTreeMap<u32, f32> = BTreeMap::new();
        for (poly, island) in self.index.island.iter().enumerate().filter(|(_, island)| **island != 0) {
            let (tile, local) = self.split(poly as u32);
            *sizes.entry(*island).or_default() += self.tiles[tile].polys[local].size;
        }
        let mut islands: Vec<f32> = sizes.into_values().collect();
        islands.sort_by(|a, b| b.total_cmp(a));
        View {
            settings: self.settings_now(),
            pieces: self.pieces().iter().map(|(name, p)| (name.clone(), piece(p))).collect(),
            links: self.links().clone(),
            version: self.version,
            tiles: self.tiles.len(),
            polygons: self.polygon_count(),
            islands,
        }
    }

    fn from_file(mut file: file::NavMesh, reader: &mut Reader) -> Option<Self> {
        for (name, grid) in file.grounds {
            file.pieces.entry(name).or_default().grid = Some(grid.into());
        }
        for (name, text) in file.triangles {
            // A letter can stand for a whole number.
            if !reader.make(text.len().saturating_mul(4)) {
                return None;
            }
            if file.pieces.entry(name.clone()).or_default().unpack(&text).is_none() {
                reader.problem(
                    format!("the triangles of piece `{name}` are damaged"),
                    "use a save as the engine wrote it",
                );
                return None;
            }
        }
        let made = plan(&file.settings).and_then(|plan| {
            if let Some(saved) = file.map {
                let (stream, mut links, others) = Stream::restore(file.settings, saved, file.source, reader)?;
                links.extend(file.links);
                return stream.restore_edits(
                    file.pieces,
                    file.hidden,
                    links,
                    file.costs,
                    file.version.wrapping_add(others.into()),
                );
            }
            if file.source.is_some() || !file.hidden.is_empty() || !file.costs.is_empty() {
                return Err(Fault::new("a navigation source is missing its map")
                    .fix("restore the map layout alongside its source"));
            }
            let mut mesh = Self { plan, settings: file.settings, ..Self::default() };
            mesh.put_all(file.pieces.into_iter().map(|(name, piece)| (name, Some(piece))))?;
            // Also those that hang in the air, because their ground can come back.
            Arc::make_mut(&mut mesh.links).extend(file.links);
            mesh.version = file.version;
            mesh.finish();
            Ok(mesh)
        });
        made.map_err(|fault| reader.problem(fault.cause, fault.fix)).ok()
    }
}

impl Reflect for NavMesh {
    fn visit_mut(&mut self, visit: &mut dyn FnMut(&mut dyn std::any::Any)) {
        visit(self);
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn part_kind(&self) -> Kind {
        Kind::Object
    }
    fn to_save(&self) -> Value {
        let (links, map) = if let Some(stream) = &self.stream {
            let (map, changes) = stream.save(self.links());
            (changes.to_save(), Some(map))
        } else {
            (self.links.to_save(), None)
        };
        let (mut pieces, mut triangles) = (Map::new(), Map::new());
        for (name, piece) in self.pieces() {
            if let Some((rest, text)) = piece.packed() {
                pieces.insert(name.clone(), rest.to_save());
                triangles.insert(name.clone(), text.into());
            } else {
                pieces.insert(name.clone(), piece.to_save());
            }
        }
        let mut parts: Vec<(&str, Value)> = vec![
            ("settings", self.settings.to_save()),
            ("pieces", pieces.into()),
            ("links", links),
            ("version", self.version.into()),
        ];
        let grounds =
            self.pieces().iter().filter_map(|(name, piece)| Some((name.clone(), piece.grid.as_ref()?.to_save())));
        let grounds: Map<_, _> = grounds.collect();
        if !grounds.is_empty() {
            parts.push(("grounds", grounds.into()));
        }
        if !triangles.is_empty() {
            parts.push(("triangles", triangles.into()));
        }
        if let Some(map) = map {
            parts.push(("map", map.to_save()));
        }
        if let Some(stream) = &self.stream
            && let Some(source) = &stream.source
        {
            parts.push(("source", source.to_save()));
            if !stream.removed.is_empty() {
                parts.push(("hidden", stream.removed.to_save()));
            }
            if !stream.costs.is_empty() {
                parts.push(("costs", stream.costs.to_save()));
            }
        }
        Value::Object(parts.into_iter().map(|(name, value)| (name.to_owned(), value)).collect::<Map<_, _>>())
    }
    /// Computed once after each change, so it costs nothing to ask for it in every tick.
    fn hash_state(&self, hash: &mut StateHash) {
        hash.word(self.hash);
    }
    /// Each polygon and each piece is looked at to show it.
    fn more_bytes(&self, _: Cost) -> usize {
        8 * self.polygon_count() + 64 * self.pieces().len()
    }
    fn is_cheap(&self, key: &str) -> bool {
        ["settings", "links", "version"].contains(&key)
    }
    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        self.view().each_part(visit);
    }
    fn with_part(&self, key: &str, visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
        match key {
            "settings" => visit(&self.settings_now()),
            "links" => visit(self.links()),
            "version" => visit(&self.version),
            _ => return self.view().with_part(key, visit),
        }
        true
    }
    fn overlay_lines(&self, overlay: &str, draw: &mut dyn FnMut(Vec3, Vec3, Color)) {
        if overlay == "nav" {
            self.overlay().lines.iter().for_each(|line| draw(line.from, line.to, line.color));
        }
    }
    /// Links and the costs of areas can be changed by path. For the rest there are methods.
    fn set_at(&mut self, path: &[&str], value: &Value, reader: &mut Reader) {
        let before = reader.problems().len();
        match path {
            [] => {
                // What the value does not name stays as it is.
                let mut whole = self.to_save();
                match (&mut whole, value) {
                    (Value::Object(whole), Value::Object(named)) => whole.extend(named.clone()),
                    _ => return reader.expected("the parts of a mesh by name", value),
                }
                if let Some(mesh) = Self::from_value(&whole, reader).filter(|_| reader.problems().len() == before) {
                    *self = mesh;
                }
            }
            ["links", rest @ ..] => {
                let mut links = self.links().clone();
                reader.within("links", |reader| links.set_at(rest, value, reader));
                if reader.problems().len() == before {
                    self.links = Arc::new(links);
                    self.version = self.version.wrapping_add(1);
                    self.finish();
                }
            }
            ["settings", "areas", area] => {
                let cost = reader.within("settings/areas", |reader| reader.within(area, |r| f32::from_value(value, r)));
                if let Some(cost) = cost {
                    self.set_area_cost(area, cost);
                }
            }
            _ => reader.problem(
                "this part of a mesh can only be seen",
                "change `links/...` or `settings/areas/...`, or let the game call `put` and `remove`",
            ),
        }
    }
    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        // A few numbers can stand for a ground of any size.
        if reader.is_finite() {
            reader.problem("only the game builds a mesh", "write its `links/...` or `settings/areas/...`");
            return None;
        }
        let file = file::NavMesh::from_value(value, reader)?;
        Self::from_file(file, reader)
    }
    fn copy_state(&self, _: &mut Reader) -> Option<Self> {
        Some(self.clone())
    }
    fn when_absent(_: bool) -> Option<Self> {
        Some(Self::default())
    }
    fn describe(shapes: &mut Shapes) -> Shape {
        file::NavMesh::describe(shapes)
    }
}

#[test]
fn a_reflected_mesh_can_be_asked_for_a_path_in_place() {
    use agentengine_core::Aabb;
    use agentengine_reflect::state_hash;

    let floor = Piece::block(Aabb::new(Vec3::new(0., -1., 0.), Vec3::new(10., 1., 10.)));
    let mesh = NavMesh::build(NavSettings::default(), [("floor", floor)]).unwrap();
    let before = (mesh.version(), state_hash(&mesh));
    let state: &dyn Reflect = &mesh;
    let borrowed = state.as_any().unwrap().downcast_ref::<NavMesh>().unwrap();
    assert!(borrowed.path(Vec3::new(2., 0., 2.), Vec3::new(8., 0., 8.)).is_ok());
    assert_eq!(before, (mesh.version(), state_hash(&mesh)));
}
