//! The same generator serves the command line and a harness that wants the texts and poses in memory.
mod buildings;
mod glb;
mod models;
mod walk;

use agentengine_core::{Fault, Result};
use agentengine_world::Random;
pub use models::Model;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::{fs, path::Path};
use walk::Walk;
pub use walk::{Action, Leg};

pub const HZ: u32 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Town,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Town => "town",
        }
    }

    fn cell(self) -> i32 {
        match self {
            Self::Plain => 250,
            Self::Town => 48,
        }
    }
}

pub struct Fixture {
    /// Paths relative to assets, ready for Scenes::from_texts.
    pub assets: BTreeMap<String, String>,
    /// Heavy geometry is generated only on write. A harness can also write just one model.
    pub models: Vec<Model>,
    /// In order. Apply leg.pose(1) through leg.pose(leg.ticks) to the player.
    pub walk: Vec<Leg>,
}

impl Fixture {
    /// Write to a fresh assets folder. A leftover cell would still match the wildcard.
    pub fn write(&self, root: &Path) -> Result {
        let problem = |path: &Path, error: std::io::Error| {
            Fault::from(error)
                .at(path.display().to_string(), 0)
                .fix("choose a writable folder without an assets directory")
        };
        if let Some(folder) = root.parent() {
            fs::create_dir_all(folder).map_err(|e| problem(folder, e))?;
        }
        fs::create_dir(root).map_err(|e| problem(root, e))?;
        for (name, text) in &self.assets {
            let path = root.join(name);
            let parent = path.parent().unwrap();
            fs::create_dir_all(parent).map_err(|e| problem(parent, e))?;
            fs::write(&path, text).map_err(|e| problem(&path, e))?;
        }
        if !self.models.is_empty() {
            let folder = root.join("models");
            fs::create_dir(&folder).map_err(|e| problem(&folder, e))?;
            for &model in &self.models {
                let path = root.join(model.file());
                fs::File::create(&path).and_then(|file| model.write(file)).map_err(|e| problem(&path, e))?;
            }
        }
        Ok(())
    }
}

/// The baseline omits the map and its one component. All geometry and every pose stay the same.
pub fn generate(kind: Kind, seed: u64, baseline: bool) -> Fixture {
    let name = kind.name();
    let cell = kind.cell();
    let near = if kind == Kind::Plain { 384 } else { 72 };
    let mut world = Builder {
        kind,
        random: Random::new(seed),
        assets: BTreeMap::new(),
        houses: 0,
        map: format!("cell = {cell}\nnear = {near}\nahead = 45\nalways = [\"{name}-always\"]\ncells = \"{name}/*\"\n"),
    };
    world.assets.insert("prefabs/house.toml".into(), buildings::HOUSE.into());
    world.assets.insert("prefabs/rooms.toml".into(), buildings::ROOMS.into());
    let walk = match kind {
        Kind::Plain => plain(&mut world),
        Kind::Town => town(&mut world),
    };
    let first = &walk.legs[0];
    let start = first.pose(0).position;
    let mut always = format!(
        "# Seed {seed}\n[entities.sky]\nsky.mood = \"day\"\n\n[entities.player]\nat = [{}, {}, {}]\n\
         transform.rotation = [0, {}, 0]\ncamera.fov = 65\n",
        start.x, start.y, start.z, first.yaw
    );
    if !baseline {
        always.push_str("anchor = {}\n");
        world.assets.insert(format!("maps/{name}.toml"), world.map);
    }
    world.assets.insert(format!("scenes/{name}-always.toml"), always);
    world.assets.insert(
        format!("scenes/{name}-all.toml"),
        format!("include = [\"{name}-always\", \"{name}/*\", \"{name}-rooms/*\"]\n"),
    );
    world.assets.insert(format!("walks/{name}.toml"), walk.text());
    let models = match kind {
        Kind::Plain => vec![],
        Kind::Town => vec![Model::Hall, Model::Scan(seed)],
    };
    Fixture { assets: world.assets, models, walk: walk.legs }
}

struct Builder {
    kind: Kind,
    random: Random,
    assets: BTreeMap<String, String>,
    houses: u32,
    map: String,
}

impl Builder {
    fn cell(&mut self, x: i32, z: i32) -> &mut String {
        self.assets.entry(format!("scenes/{}/{x}_{z}.toml", self.kind.name())).or_default()
    }

    /// Both roots are at the threshold in world metres. Neither scene needs a parent in another scene.
    fn house(&mut self, x: i32, z: i32) -> u32 {
        self.houses += 1;
        let id = self.houses;
        let size = self.kind.cell();
        let roof = self.random.pick(&["#72463c", "#485363", "#426264", "#674d57"]).unwrap();
        let cloth = self.random.pick(&["#448c87", "#ba754d", "#505c94", "#af5562"]).unwrap();
        let plain = self.kind == Kind::Plain;
        let cell = self.cell(x.div_euclid(size), z.div_euclid(size));
        writeln!(
            cell,
            "\n[entities.house-{id}]\nprefab = \"house\"\nat = [{x}, 0, {z}]\nparts.roof.material.color = \"{roof}\""
        )
        .unwrap();
        if plain {
            cell.push_str(
                "parts.yard = { at = [0, 0, -7], clearing = { size = [18, 22], soft = 0 }, \
                           stamp.flatten = { size = [16, 20], height = 0, soft = 20 } }\n",
            );
        }
        let rooms = format!("{}-rooms/{id}", self.kind.name());
        self.assets.insert(
            format!("scenes/{rooms}.toml"),
            format!("[entities.rooms-{id}]\nprefab = \"rooms\"\nat = [{x}, 0, {z}]\nparts.cushion.material.color = \"{cloth}\"\n"),
        );
        writeln!(self.map, "\n[places.rooms-{id}]\nscene = \"{rooms}\"\ndoors = [\"house-{id}.door\"]").unwrap();
        id
    }
}

fn plain(world: &mut Builder) -> Walk {
    let size = world.kind.cell();
    let mut lots = Vec::new();
    for z in -8..8 {
        for x in -8..8 {
            let (cx, cz) = (x * size + size / 2, z * size + size / 2);
            let hills = world.random.whole(0, 1_000_000_000);
            let trees = world.random.whole(0, 1_000_000_000);
            let species = world.random.pick(&["tree", "birch", "pine"]).unwrap();
            let cell = world.cell(x, z);
            // Level both sides of every seam at world Y = 0, including the first row of samples.
            // The solid trees need their own entity so they can have a collider beside the terrain's.
            writeln!(
                cell,
                r#"[entities.hills-{x}_{z}]
at = [{cx}, -12, {cz}]
parts.forest.at = [0, 0, 0]
parts.forest.scatter = {{ plant = "{species}", seed = {trees}, density = 2.4, spacing = 3.5, limits.clumps = 0.55 }}
terrain = {{ kind = "hills", size = [{size}, {size}], cell = 1, height = 24, seed = {hills}, stamps = [
    {{ flatten = {{ at = [-125, 0], size = [6, 250], height = 12, soft = 32 }} }},
    {{ flatten = {{ at = [125, 0], size = [6, 250], height = 12, soft = 32 }} }},
    {{ flatten = {{ at = [0, -125], size = [250, 6], height = 12, soft = 32 }} }},
    {{ flatten = {{ at = [0, 125], size = [250, 6], height = 12, soft = 32 }} }},"#
            )
            .unwrap();
            if z == 0 {
                cell.push_str(
                    "    { flatten = { size = [250, 14], height = 12, soft = 28 } },
    { path = { points = [[-125, 0], [125, 0]], width = 5 } },
] }
clearing = { size = [250, 12], soft = 0 }
",
                );
            } else {
                cell.push_str("] }\n");
                lots.push((cx, cz));
            }
        }
    }

    let mut walk = Walk::new(-1970, 125);
    for x in (-8..-3).chain(3..8) {
        if x == 3 {
            walk.go(Action::Teleport, 770, 125);
        }
        for offset in [60, 190] {
            let x = x * size + offset;
            let id = world.house(x, 121);
            walk.visit(id, x, 121);
        }
    }
    // The return crosses every cell along the road, including those skipped by the teleport.
    walk.go(Action::Sprint, 1980, 125);
    walk.go(Action::Sprint, -1980, 125);
    walk.go(Action::Slow, -1970, 125);
    world.random.shuffle(&mut lots);
    for (x, z) in lots.into_iter().take(20) {
        world.house(x, z);
    }
    walk
}

fn town(world: &mut Builder) -> Walk {
    let size = world.kind.cell();
    let mut walk = Walk::new(-140, -4);
    for z in -1..=0 {
        if z == 0 {
            walk.go(Action::Sprint, 120, -4);
            walk.go(Action::Slow, 120, -14);
            walk.go(Action::Slow, 120, -4);
            walk.go(Action::Teleport, -143, 44);
        }
        for x in -3..2 {
            let (west, north) = (x * size, z * size);
            let (cx, cz) = (west + size / 2, north + size / 2);
            writeln!(
                world.cell(x, z),
                r##"[entities.street-{x}_{z}]
at = [{cx}, -0.2, {cz}]
mesh.box.size = [{size}, 0.4, {size}]
material.color = "#494e54"
solid = {{}}

[entities.paving-{x}_{z}]
at = {{ grid = [3, 1, 2], step = [16, 1, 24], from = [{}, 0.005, {}] }}
mesh.plane.size = [12, 18]
material.color = "#928c81""##,
                west + 8,
                north + 9
            )
            .unwrap();
            for row in [16, 40] {
                for column in [8, 24, 40] {
                    // Vary the setbacks away from the walk. The same route fits every seed.
                    let visit = row == 40 && column != 24;
                    let offset = if visit { 0 } else { world.random.whole(-1, 1) as i32 };
                    let (x, z) = (west + column, north + row + offset);
                    let id = world.house(x, z);
                    if visit {
                        walk.visit(id, x, z);
                    }
                }
            }
        }
    }
    world.cell(2, -1).push_str(buildings::SCAN);
    world.cell(2, 0).push_str(buildings::HALL);
    walk.go(Action::Sprint, 120, 44);
    walk.go(Action::Slow, 120, 12);
    walk.go(Action::Slow, 120, 44);
    walk.go(Action::Sprint, -143, 44);
    walk.go(Action::Sprint, -143, -4);
    walk.go(Action::Slow, -140, -4);
    walk
}
