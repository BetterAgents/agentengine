//! Keeps the scene of the renderer like the world. Needs no graphics card.
mod blockers;
pub(crate) mod lighting;
mod made;
mod pages;
mod rest;
mod rooms;
use crate::dye;
use crate::figures;
use crate::functions::{self, Called, Drawn, is_clear};
use crate::library::Library;
use crate::look::{Finish, Flash, Hidden, Light, Look, Material, Mesh, NoReflection};
use crate::places::Places;
use crate::probes::{self, Still};
use crate::scenery::{self, Scenery};
use crate::shapes;
use crate::surface::{self, Left, Rich, Sway};
use crate::trail::Trails;
use crate::veil::{self, Fades, Line};
use crate::water::{Water, Waters};
use agentengine_animation::{Animator, Rig, Shown, twist};
use agentengine_core::{Aabb, Basis, Color, Fault, Transform3D, Vec2, Vec3, Vec4};
use agentengine_land::TerrainLook;
use agentengine_particles::Emitter;
use agentengine_render::{
    self as render, Content, Figure, Function, Instance, LampShadow, MultiMesh, Node, NodeId, Scene, Shadow,
    Skin as Suit, Spot, Surface, Texture, models, params,
};
use agentengine_world::{Entity, Reading, World};
pub use rooms::Opening;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

params! {
    /// Of the shader `soft`. The color, the metal and the light of its own belong to the copy.
    struct Soft("soft") {
        unshaded: bool = false,
        normal_scale: f32 = 0.,
        /// For a figure, which has all of it here.
        alone: bool = false,
        /// The alpha is the blue of its own light.
        tint: Color = Color::WHITE,
        /// Metal, roughness, and the red and green of its own light.
        surface: Vec4 = Vec4::new(0., 1., 0., 0.),
        albedo_texture: Texture = white,
        normal_texture: Texture = white,
        metal_texture: Texture = white,
    }
}
params! {
    struct SoftGlass("soft_glass") {
        tint: Color = Color::WHITE,
    }
}
params! {
    struct Contact("contact") {
        radius: f32 = 0.5,
        strength: f32 = 1.,
    }
}

impl Soft {
    /// The material, or the same with a surface function of the game in it.
    fn with(self, function: Option<&Called>) -> render::Material {
        let Some(own) = function else { return render::Material::new(self) };
        let Self { unshaded, normal_scale, alone, tint, surface, albedo_texture, normal_texture, metal_texture } = self;
        let numbers = own.numbers();
        let mut material = render::Material::with_function(
            &own.name,
            Drawn {
                unshaded,
                normal_scale,
                alone,
                tint,
                surface,
                numbers,
                albedo_texture,
                normal_texture,
                metal_texture,
            },
        );
        material.reach = own.reach().unwrap_or_default();
        material
    }
}

/// The color of a plane without a material.
const GROUND: Color = Color::rgb(0.6, 0.62, 0.64);

/// A mesh that many entities can share.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Form {
    /// Made for a side between 2^(n-1) and 2^n metres and scaled to the wanted size, so that all boxes are one
    /// mesh, but a hill is still round.
    Unit(Kind, i8),
    /// Of an exact size, with the numbers as bits. The last says how often a texture repeats.
    Exact(Kind, [u32; 5]),
    /// A surface of a model.
    Piece(String, u32, u32),
    /// The same with all that its own material can ask for.
    Whole(String, u32, u32),
    /// A range in the cooked page directory, once for each model node.
    Pages(String, usize, usize),
    /// A part of a mesh that a component describes, and how often a texture repeats along a metre.
    Made(Arc<str>, u32, u32),
    /// In place of a missing model.
    Missing,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Box,
    Rounded,
    Ball,
    Capsule,
    Cylinder,
    Cone,
    Torus,
    Plane,
    Screen,
    Wedge,
}

/// The last bit of `apart`. The middle bits hold a portrait number.
const OMIT_REFLECTION: u32 = 1 << 31;

/// What entities have to share to be drawn at once.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    cell: Option<render::DrawCell>,
    form: Form,
    skin: Skin,
    shadow: bool,
    /// Only its shadow is drawn.
    unseen: bool,
    /// Glass is sorted by distance, a mirrored mesh is turned inside out, and copies of a heavy one that are drawn at
    /// once would all be as fine as the nearest. So each has a node of its own.
    alone: Option<usize>,
    /// The first bit: it moves, and the decals on the scenery leave it out. The middle bits: which of `Stage::alone` it is a
    /// part of, from 1, as a picture of one figure must not show another one of the same swords.
    apart: u32,
    lamp_mask: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Skin {
    finish: Finish,
    polish: bool,
    texture: Option<String>,
    normal: Option<(String, u32)>,
    /// The second picture of a surface function.
    orm: Option<String>,
    /// A material of a model, by its number, in place of all others.
    file: Option<(String, u32)>,
    /// Only the opaque parts of a file that meet water need this variant.
    band: Option<Box<crate::water::Band>>,
    /// What needs another shader, in place of the pictures above.
    rich: Option<Rich>,
    /// The surface function of the game, beside the pictures above.
    function: Option<Called>,
    /// All opaque parts of a bank share one editable material per slot in the world.
    bank: Option<usize>,
}

impl Skin {
    fn of(look: &Material, wind: Option<(&Sway, Vec4)>, library: &Library) -> Self {
        let function = Called::of(look, library).filter(|_| wind.is_none());
        let rich = Rich::new(look, wind);
        let lit = look.finish == Finish::Lit && rich.is_none();
        Self {
            finish: look.finish,
            polish: look.polish && look.finish == Finish::Lit && !function.as_ref().is_some_and(|own| own.clear),
            texture: look.texture.clone().filter(|_| !look.finish.transparent() && rich.is_none()),
            normal: look.normal.clone().filter(|_| lit).map(|file| (file, 1f32.to_bits())),
            orm: look.orm.clone().filter(|_| function.is_some()),
            file: None,
            band: None,
            rich,
            function,
            bank: None,
        }
    }

    /// What is behind it can be seen, by its finish or by the function of the game.
    fn is_clear(&self) -> bool {
        self.finish.transparent() || self.function.as_ref().is_some_and(|function| function.clear)
    }
    /// The function of the game moves its points.
    fn moves(&self) -> bool {
        self.function.as_ref().is_some_and(|function| function.reach().is_some())
    }
    /// The function of the game leaves holes in it.
    fn has_holes(&self) -> bool {
        self.function.as_ref().is_some_and(|function| function.cuts)
    }

    fn plain(&self, library: &Library) -> render::Material {
        let soft = Soft {
            unshaded: self.finish == Finish::Unshaded,
            normal_scale: self.normal.as_ref().map_or(0., |(_, strength)| f32::from_bits(*strength)),
            albedo_texture: self.texture.as_ref().map_or(Texture::White, |file| library.texture(file)),
            normal_texture: self.normal.as_ref().map_or(Texture::White, |(file, _)| library.texture(file)),
            metal_texture: self.orm.as_ref().map_or(Texture::White, |file| library.texture(file)),
            ..Soft::default()
        };
        soft.with(self.function.as_ref())
    }
}

/// The same opaque finish on an assembly of scattered models as on one mesh.
pub(crate) fn coating(look: &Material, wind: Option<(&Sway, Vec4)>, library: &Library) -> render::Material {
    let skin = Skin::of(look, wind, library);
    let mut material = match &skin.rich {
        Some(rich) => rich.material(library),
        None => skin.plain(library),
    };
    material.polish = skin.polish;
    material
}

/// The colour and numbers that the soft and rich shaders take from a copy.
pub(crate) fn pigment(look: &Material) -> (Color, [f32; 4]) {
    let light = surface::light(look);
    let color = if look.finish.transparent() { look.color } else { Color { a: light[2], ..look.color } };
    (color, [look.metallic, look.roughness, light[0], light[1]])
}

struct Group {
    key: Key,
    blocker: Option<Aabb>,
    /// How many entities have parts here.
    users: usize,
    /// A cell can arrive or leave in batches. Its static groups still stream.
    previous_users: usize,
    /// Editable rows stay editable while the whole group is hidden.
    live_copies: bool,
    glass: bool,
    /// How a flash is mixed into its copies.
    flash: Mix,
    mesh: render::Mesh,
    /// Only CPU inspection needs unpacked pages. Release them with this group.
    inspected: Option<Box<std::sync::OnceLock<agentengine_core::Result<Surface>>>>,
    /// It is of a file and has coarser versions, which are chosen by how large the node is.
    levels: bool,
    material: render::Material,
    shadow: bool,
    unseen: bool,
    node: Option<NodeId>,
    /// Whose copies these are, by the place in `items`.
    owners: Vec<usize>,
    next: Vec<Instance>,
    /// Orders the groups by the state alone: the first entity, and which part of it.
    first: (usize, usize),
    apart: u32,
    /// A page of the game is on it. Their names come and go, so it does not wait for another user.
    paged: bool,
}

/// Where the color of a [`Flash`] goes.
#[derive(Clone, Copy, PartialEq)]
enum Mix {
    /// Into its own light, in place of the color.
    Light,
    /// Into the color, which is all there is.
    Color,
    /// The same for the material of a file, which has its own light and adds this one.
    Glow,
}

/// One mesh of an entity.
#[derive(Clone)]
struct Part {
    group: usize,
    place: Transform3D,
    color: Color,
    custom: [f32; 4],
    /// Of something that fades, and is no glass.
    look: Option<Arc<surface::Fading>>,
}

/// A mesh of an entity that fades. Its shadow is the one of its group.
struct Veil {
    look: Arc<surface::Fading>,
    left: Left,
    mesh: render::Mesh,
    material: render::Material,
    node: NodeId,
    owner: usize,
    place: Transform3D,
}

/// The same before it has a node: which entity and part, and what it needs.
type Faded = ((usize, usize), (Arc<surface::Fading>, Left, render::Mesh, usize, Transform3D));

struct Seen {
    cell: Option<render::DrawCell>,
    stationary: bool,
    entity: Entity,
    /// Something may have changed while it was hidden or had no finite place, and nobody has looked since.
    missed: bool,
    contact: Option<u64>,
    mesh: Mesh,
    material: Option<Material>,
    look: Option<Look>,
    sway: Option<Sway>,
    bank: Option<Box<TerrainLook>>,
    weather: Option<Box<crate::materials::Treatment>>,
    weathering: bool,
    parts: Arc<[Part]>,
    /// The chunks of blocks that the parts are of.
    chunks: Option<Box<made::Chunks>>,
    /// Kept while it stays where it is: to turn eight corners of all things in each picture takes long.
    item: Item,
    unseen: bool,
    fades: bool,
    apart: u32,
    lamp_mask: Option<u32>,
    /// It stands for the light of its surroundings, or its shadow moves in it.
    stands: bool,
    moving: bool,
    /// It stands still, and only what is between the eye and whom it follows can make it look different.
    rest: Option<rest::Resting>,
}

/// Two graphs can bend the same model in different ways: how, with how many joints for a vertex, and with extra joints
/// for a twist or not.
type Bending = (models::Skinning, u8, bool);

fn bending(animator: &Animator, library: &Library) -> Bending {
    let rules = library.figures().graph(&animator.graph).map(|graph| graph.figure).unwrap_or_default();
    let method = match rules.skin {
        twist::Skin::Linear => models::Skinning::Linear,
        twist::Skin::Dual => models::Skinning::Dual,
        twist::Skin::Mixed => models::Skinning::Mixed,
    };
    (method, rules.joints, rules.twist)
}

/// An entity with bones.
struct Dressed {
    model: String,
    bending: Bending,
    material: Option<Material>,
    /// The same with all that the files of materials bring.
    whole: Option<Material>,
    /// One can see through that.
    clear: bool,
    look: Option<Look>,
    /// One for each surface, in place of those of the model.
    outfit: Vec<Option<render::Material>>,
    /// One handle in the cache and one per figure wearing this look.
    dyes: Option<Arc<Vec<render::Material>>>,
    /// The color of a flash and its strength. A private outfit can stay after it ends.
    flash: Option<[f32; 4]>,
    private: Vec<Option<render::Material>>,
    /// How much of it is left before the eye, and what it wears then.
    thin: Option<(f32, Vec<Option<render::Material>>)>,
    figure: Figure,
    mesh: render::Mesh,
    node: Option<NodeId>,
    owner: usize,
    place: Transform3D,
    unseen: bool,
}
impl Dressed {
    /// What its node wears: one material for everything, or one for each surface.
    fn worn(&self, library: &Library) -> (Option<render::Material>, Vec<Option<render::Material>>) {
        match &self.thin {
            Some((_, worn)) => (None, worn.clone()),
            None if !self.private.is_empty() => (None, self.private.clone()),
            None => (self.whole.as_ref().map(|own| whole(own, library)), self.outfit.clone()),
        }
    }

    fn alone(&self) -> bool {
        self.dyes.as_ref().is_some_and(|dyes| Arc::strong_count(dyes) == 2)
    }

    /// Restore every field exactly, including the blue light stored in tint.a.
    /// Keep the order of materials: two surfaces that shared one must still share it.
    fn restore(&self) -> bool {
        if !self.alone() || self.outfit.len() != self.private.len() {
            return false;
        }
        let mut rows = Vec::with_capacity(self.outfit.len());
        for (i, (base, worn)) in self.outfit.iter().zip(&self.private).enumerate() {
            let (Some(base), Some(worn)) = (base, worn) else { return false };
            if base.shader() != worn.shader()
                || base.next_pass.is_some()
                || base.polish
                || base.priority != 0
                || base.reach != worn.reach
                || self.outfit[..i].iter().flatten().any(|m| m.same(base))
            {
                return false;
            }
            let Some(params) = base.get::<Soft>() else { return false };
            rows.push((worn, params));
        }
        rows.into_iter().all(|(worn, params)| worn.set(params).is_ok())
    }
}

/// A surface as it is in the picture, for somebody who asks what is there.
pub struct Shell<'a> {
    /// The place in `items`.
    pub owner: usize,
    pub place: Transform3D,
    pub points: Cow<'a, [Vec3]>,
    pub surface: &'a Surface,
    pub glass: bool,
}

/// The boxes around whatever has [`Fades`], each with all its parts. In a wood every tree can be one.
#[derive(Default)]
struct Roofs {
    boxes: Vec<(Entity, Aabb)>,
    /// Where in `boxes` an entity is, by its index.
    at: Vec<Option<u32>>,
}

impl Roofs {
    fn add(&mut self, holder: Entity, part: Aabb) {
        let index = holder.index();
        if self.at.len() <= index {
            self.at.resize(index + 1, None);
        }
        match self.at[index] {
            Some(known) => {
                let whole = &mut self.boxes[known as usize].1;
                *whole = whole.merge(part);
            }
            None => {
                self.at[index] = Some(self.boxes.len() as u32);
                self.boxes.push((holder, part));
            }
        }
    }
    fn of(&self, holder: Entity) -> Option<Aabb> {
        let known = (*self.at.get(holder.index())?)?;
        Some(self.boxes[known as usize].1)
    }
}

/// What was drawn of an entity.
#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub entity: Entity,
    pub place: Transform3D,
    /// Before `place`.
    pub bounds: Aabb,
    /// A plane, which is probably the ground.
    pub flat: bool,
    around: Aabb,
}
impl Item {
    pub fn new(entity: Entity, place: Transform3D, bounds: Aabb, flat: bool) -> Self {
        Self { entity, place, bounds, flat, around: around(place, bounds) }
    }
    /// The box around it in the world.
    pub fn around(&self) -> Aabb {
        self.around
    }
}

/// The box around a box that was turned.
pub fn around(place: Transform3D, bounds: Aabb) -> Aabb {
    let first = place * bounds.get_endpoint(0);
    (1..8).fold(Aabb::new(first, Vec3::ZERO), |all, i| all.expand(place * bounds.get_endpoint(i)))
}

/// A surface of a model with its place in it.
struct Piece {
    form: Form,
    place: Transform3D,
    bounds: Aabb,
    look: Material,
    /// Its number in the file.
    material: Option<u32>,
    opaque: bool,
    /// The surface with its own material, if `look` cannot tell all about that.
    own: Option<Own>,
}
struct Own {
    form: Form,
    file: (String, u32),
    /// It is mixed with what is behind it.
    glass: bool,
    /// Almost the same for the wind, whose shader wants a [`Material`].
    leaves: Option<Material>,
}

pub struct Stage {
    pub scene: Scene,
    pub(crate) distant: Option<Box<crate::distant::Distant>>,
    cell: Option<render::DrawCell>,
    pub items: Vec<Item>,
    meshes: HashMap<Form, render::Mesh>,
    /// The same with more points, for a surface function that moves them.
    finer: HashMap<Form, render::Mesh>,
    weather: crate::materials::Weather,
    /// A mesh that a component describes has been drawn. Few games have one.
    is_described: bool,
    skins: HashMap<Skin, render::Material>,
    models: HashMap<(String, String), Arc<Vec<Piece>>>,
    paged: pages::Models,
    groups: Vec<Group>,
    keys: HashMap<Key, usize>,
    /// Groups with a rich material that nobody uses at the moment.
    spare: Vec<usize>,
    /// Groups of [`Form::Made`] that have lost their last user, and those that are free to become another one.
    stale: Vec<usize>,
    holes: Vec<usize>,
    /// What a component describes, as long as no version changes.
    described: Vec<(Entity, Mesh)>,
    seen: Vec<Option<Seen>>,
    rest: rest::Rest,
    /// How many entities of the last picture it has looked at. The others stood still.
    pub(crate) looked: usize,
    versions: [u64; 5],
    library: u32,
    /// Of [`crate::paint::Papers`].
    papers: u32,
    /// One for each way of bending a model, with its materials. `None` after a fault.
    suits: HashMap<(String, Bending), Option<(Suit, Vec<render::Material>)>>,
    /// The materials of a model in a [`Look`], by [`crate::dye::key`], and what the renderer has of those of a figure.
    clothes: HashMap<String, Arc<agentengine_assets::Model>>,
    /// The colors of a look for several models that one of them has, and what is wrong with those that nobody has.
    shared: BTreeMap<String, (BTreeSet<String>, BTreeMap<String, Fault>)>,
    outfits: HashMap<String, Arc<Vec<render::Material>>>,
    figures: BTreeMap<Entity, Dressed>,
    /// The last is whether it stands still.
    pub(crate) lights: Vec<(Entity, NodeId, Option<(Light, bool)>)>,
    pub(crate) still: Still,
    pub(crate) fixtures: Option<Box<probes::Fixtures>>,
    contact: Option<(NodeId, render::Material, [f32; 2])>,
    pub(crate) waters: Waters,
    trails: Trails,
    /// Whether the entity that is arranged now belongs to those that decals leave out.
    apart: u32,
    lamp_mask: Option<u32>,
    pub scenery: Scenery,
    pub(crate) backdrop: scenery::backdrop::Backdrop,
    pub faults: Vec<Fault>,
    /// What is drawn inside out. Light, sound and rays go on with it, so it is no fault for them.
    pub mirrored: Vec<Fault>,
    /// The first is so near to the camera that only its shadow is drawn, with all that belongs to it but the second.
    pub unseen: Option<[Entity; 2]>,
    /// The same for one that is near, but not that near, and how much of it is left.
    pub thin: Option<([Entity; 2], f32)>,
    /// What the entity that is arranged now had before, if nothing but its blocks is another, and what it has now.
    before: Option<(Box<made::Chunks>, Arc<[Part]>)>,
    chunks: Option<Box<made::Chunks>>,
    /// Whether the entity that is arranged now is not drawn.
    is_unseen: bool,
    /// Whether somebody has a layer of its own.
    is_apart: bool,
    /// Who stands alone in a picture. It has to be known before `sync`.
    pub alone: Vec<Entity>,
    /// Things around this line fade, but for the one that is followed and the camera.
    pub fading: Option<(Line, [Entity; 2])>,
    veils: BTreeMap<(usize, usize), Veil>,
    /// Whether the entity that is arranged now fades.
    is_fading: bool,
    /// The boxes of roofs and storeys above whom the camera follows, and how much is left of them.
    over: Vec<(Aabb, f32)>,
    /// Emitters on one of them that is gone.
    pub gone: BTreeSet<Entity>,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            scene: Scene::new(),
            distant: None,
            cell: None,
            items: Vec::new(),
            meshes: HashMap::new(),
            finer: HashMap::new(),
            weather: crate::materials::Weather::default(),
            is_described: false,
            skins: HashMap::new(),
            models: HashMap::new(),
            paged: pages::Models::default(),
            groups: Vec::new(),
            keys: HashMap::new(),
            spare: Vec::new(),
            stale: Vec::new(),
            holes: Vec::new(),
            described: Vec::new(),
            seen: Vec::new(),
            rest: rest::Rest::default(),
            looked: 0,
            versions: [u64::MAX; 5],
            library: 0,
            papers: 0,
            suits: HashMap::new(),
            clothes: HashMap::new(),
            shared: BTreeMap::new(),
            outfits: HashMap::new(),
            figures: BTreeMap::new(),
            lights: Vec::new(),
            still: Still::default(),
            fixtures: None,
            contact: None,
            waters: Waters::default(),
            trails: Trails::default(),
            apart: 0,
            lamp_mask: None,
            scenery: Scenery::default(),
            backdrop: scenery::backdrop::Backdrop::default(),
            faults: Vec::new(),
            mirrored: Vec::new(),
            unseen: None,
            thin: None,
            before: None,
            chunks: None,
            is_unseen: false,
            is_apart: false,
            alone: Vec::new(),
            fading: None,
            veils: BTreeMap::new(),
            is_fading: false,
            over: Vec::new(),
            gone: BTreeSet::new(),
        }
    }
}

/// Whether anything in this world needs the renderer.
pub fn has_scene(world: &World) -> bool {
    made::any(world)
        || world.first::<crate::Camera>().is_some()
        || world.first::<Light>().is_some()
        || world.first::<crate::Sky>().is_some()
        || world.first::<crate::MirrorRoom>().is_some()
        || world.first::<crate::BlocksLight>().is_some()
        || world.first::<Animator>().is_some()
        || world.first::<Water>().is_some()
        || scenery::has_scenery(world)
        || world.all::<Emitter>().any(|(entity, _)| !agentengine_particles::is_flat(world, entity))
}

impl Stage {
    /// Take over what has changed. `exact` also puts everything into the order that follows from the state
    /// alone, whatever was drawn before, so that equal states give equal pictures.
    pub fn sync(
        &mut self,
        (world, sky): (&World, &crate::Sky),
        places: &Places,
        weight: f64,
        figures: &[(Entity, Shown)],
        library: &Library,
        exact: bool,
    ) {
        self.sync_map((world, sky, None, [true, false]), places, weight, figures, library, exact);
    }

    pub(crate) fn sync_map(
        &mut self,
        (world, sky, map, [cull_rooms, cull_hidden]): (&World, &crate::Sky, Option<&agentengine_scene::Map>, [bool; 2]),
        places: &Places,
        weight: f64,
        figures: &[(Entity, Shown)],
        library: &Library,
        exact: bool,
    ) {
        let papers = library.papers().version();
        if self.library != library.version() || self.papers != papers {
            self.forget();
            (self.library, self.papers) = (library.version(), papers);
        }
        let versions = [
            crate::made::version(world),
            world.version::<Material>(),
            world.version::<Look>(),
            world.version::<Sway>(),
            world.version::<TerrainLook>(),
        ];
        // The versions of another world could be the same.
        let compare = exact || self.versions != versions;
        if compare {
            crate::made::check(world, library);
            self.described = crate::made::described(world, library);
            self.let_go(world);
        }
        let repainted = exact || versions[1] != self.versions[1];
        crate::look::lighting::check(world, sky, repainted.then_some(library), &mut self.faults);
        if map.is_some() && compare {
            self.departed(world);
        }
        self.versions = versions;
        self.items.clear();
        for group in &mut self.groups {
            group.owners.clear();
            group.next.clear();
        }
        let hides = world.first::<Hidden>().is_some();
        let flashes = world.first::<Flash>().is_some();
        let painted = world.first::<agentengine_land::Decal>().is_some();
        let probed = probes::enabled(world, sky);
        let tracing = probed && sky.rays.is_some_and(|r| r.probes);
        let has_land = world.first::<TerrainLook>().is_some();
        let selective = world.first::<NoReflection>().is_some();
        let channels = world.first::<crate::LightChannels>().is_some();
        let water = self.waters.resolve(world, places, weight, library, sky.water_contact == Some(true));
        let automatic = sky.weathering == Some(true);
        let around = rest::Around {
            has: [painted, probed, tracing, has_land, selective, channels, automatic],
            water,
            alone: self.alone.clone(),
            unseen: self.unseen,
            thin: self.thin.map(|(ends, _)| ends),
            follows: self.fading.map(|(_, ends)| ends),
        };
        self.rest.begin((world, map), places, around, exact);
        let roofs = self.roofs(world, places, weight, library);
        self.gone.clear();
        if !self.over.is_empty() {
            let flames = world.all::<Emitter>().map(|(entity, _)| entity);
            self.gone = flames.filter(|one| self.over(places.global(world, *one, weight).origin) < 0.5).collect();
        }
        let climate = self.weather.climate(world, places, weight, automatic);
        let mut faded = Vec::new();
        let mut labels = BTreeMap::new();
        let described = std::mem::take(&mut self.described);
        let made = described.iter().map(|(entity, mesh)| (*entity, mesh, true));
        let (mut globals, movers, fades) = (places.of(world, weight), scenery::Movers::of(world), world.reading());
        let (lights, blocks) = (world.reading::<Light>(), world.reading::<crate::BlocksLight>());
        self.looked = 0;
        for (entity, mesh, is_made) in world.all::<Mesh>().map(|(entity, mesh)| (entity, mesh, false)).chain(made) {
            let index = entity.index();
            if self.seen.len() <= index {
                self.seen.resize_with(index + 1, || None);
            }
            let rests = self.rests(world, (entity, is_made), &roofs, &climate);
            let (mut left, mut flash) = (Left { part: 1., sieve: false }, None);
            if !rests {
                self.looked += 1;
                let mut compare = compare;
                if let Some(seen) = &mut self.seen[index] {
                    seen.rest = None;
                    seen.missed |= compare;
                    compare = seen.missed;
                }
                if hides && hidden(world, entity) {
                    continue;
                }
                let place = globals.global(entity);
                let mover = std::cell::LazyCell::new(|| movers.has(entity));
                self.is_unseen = self.unseen.is_some_and(|ends| belongs(world, entity, ends));
                let thin = self.thin.filter(|(ends, _)| belongs(world, entity, *ends)).map(|(_, left)| left);
                // What belongs to somebody whom the camera comes near to is looked at in every picture.
                let mut rest = None;
                left.part = match thin {
                    _ if self.is_unseen => 1.,
                    Some(left) => left,
                    None if self.fading.is_none() => {
                        rest = Some(rest::Resting { way: rest::Way::Never, holder: None });
                        1.
                    }
                    None => {
                        let way = self.way((world, places, weight), movers.figures, (entity, place), mesh);
                        let holder = self.fading.and_then(|_| veil::holder(world, fades, entity));
                        let known = rest::Resting { way, holder };
                        rest = Some(known);
                        let bounds = match way {
                            rest::Way::Thing => {
                                let bounds = self.box_of(entity, mesh, library);
                                [bounds, self.around_of(entity, place, bounds)]
                            }
                            _ => [Aabb::default(); 2],
                        };
                        self.left(known, (place, bounds), &roofs)
                    }
                };
                left.sieve = thin.is_some();
                self.is_fading = left.part < 0.995;
                self.is_unseen |= self.is_fading;
                let below = |one: &Entity| crate::portrait::is_below(world, entity, *one);
                let of = self.alone.iter().position(below).map_or(0, |at| at as u32 + 1);
                self.apart = of << 1 | u32::from(painted && *mover);
                self.lamp_mask = lamp_mask(world, entity, channels);
                if selective && marked::<NoReflection>(world, entity) {
                    self.apart |= OMIT_REFLECTION;
                }
                let bank = || {
                    if has_land { world.get::<TerrainLook>(entity).filter(|look| look.bank.is_some()) } else { None }
                };
                let contact = water.filter(|_| !*mover && !world.has::<Sway>(entity));
                self.cell = map
                    .and_then(|map| map.owner(entity))
                    .map(|cell| labels.entry(cell).or_insert_with(|| scenery::cell(cell)).clone());
                let stationary = self.cell.is_some()
                    && matches!(mesh, Mesh::Model { .. })
                    && !*mover
                    && !marked::<agentengine_nav::Walker>(world, entity)
                    && !marked::<agentengine_animation::Attached>(world, entity)
                    && !world.has::<crate::Water>(entity);
                let dressed = self.seen[index].as_mut().is_some_and(|seen| {
                    seen.entity == entity
                        && seen.cell == self.cell
                        && seen.stationary == stationary
                        && seen.weathering == climate.automatic
                        && climate.unchanged(seen.weather.as_deref_mut(), entity, seen.item.place.origin, place.origin)
                        && seen.contact == contact
                        && (contact.is_none() || seen.item.place == place)
                        && seen.lamp_mask == self.lamp_mask
                        && (seen.unseen, seen.fades, seen.apart) == (self.is_unseen, self.is_fading, self.apart)
                        && (!compare
                            || seen.material.as_ref() == world.get::<Material>(entity)
                                && seen.look.as_ref() == world.get::<Look>(entity)
                                && seen.sway.as_ref() == world.get::<Sway>(entity)
                                && seen.bank.as_deref() == bank())
                });
                let known = dressed && (!compare || self.seen[index].as_ref().is_some_and(|seen| seen.mesh == *mesh));
                if !place.is_finite() {
                    let fault = Fault::new(format!("the transform of `{}` is not finite", world.label(entity)));
                    self.faults.push(fault.fix("look for a division by zero in `step`"));
                    continue;
                }
                // Whoever makes the game has to know, and a player sees one thing inside out.
                if cfg!(debug_assertions) && place.basis.determinant() < 0. {
                    let cause =
                        format!("the scale of `{}` mirrors it, so its mesh is drawn inside out", world.label(entity));
                    let fault = Fault::new(cause);
                    self.mirrored.push(fault.fix("give it a scale above 0, and mirror the vertices of the mesh"));
                }
                if !known {
                    self.fixtures = None;
                    let (material, look) = (world.get::<Material>(entity), world.get::<Look>(entity));
                    let sway = world.get::<Sway>(entity).copied();
                    let mut old = self.seen[index].take();
                    let chunks = old.as_mut().filter(|_| dressed).and_then(|old| old.chunks.take());
                    self.before = chunks.zip(old.as_ref().map(|old| old.parts.clone()));
                    // Others may take its groups, but not before it has taken those that it keeps.
                    let late = old.take_if(|_| self.before.is_some());
                    old.iter().for_each(|old| self.release(&old.parts));
                    let bank = bank().cloned().map(Box::new);
                    self.weather.current = climate.on(entity, place.origin, material, sway.as_ref(), library);
                    self.waters.wet = contact.is_some() && bank.is_none() && !crate::water::dry(material, library);
                    let (parts, bounds) = self.arrange(
                        (entity, stationary),
                        mesh,
                        material,
                        (look, sway.as_ref(), bank.as_deref()),
                        place,
                        library,
                    );
                    parts.iter().for_each(|part| self.groups[part.group].users += 1);
                    late.iter().for_each(|old| self.release(&old.parts));
                    let (mesh, material, look) = (mesh.clone(), material.cloned(), look.cloned());
                    let (unseen, fades, apart) = (self.is_unseen, self.is_fading, self.apart);
                    let item = Item::new(entity, place, bounds, matches!(mesh, Mesh::Plane { .. }));
                    self.seen[index] = Some(Seen {
                        cell: self.cell.clone(),
                        stationary,
                        entity,
                        missed: false,
                        contact,
                        mesh,
                        material,
                        look,
                        sway,
                        bank,
                        weather: self.weather.current.map(Box::new),
                        weathering: climate.automatic,
                        parts,
                        chunks: self.chunks.take(),
                        item,
                        unseen,
                        fades,
                        apart,
                        lamp_mask: self.lamp_mask,
                        stands: false,
                        moving: false,
                        rest: None,
                    });
                }
                let Some(seen) = &mut self.seen[index] else { continue };
                seen.missed = false;
                let moves = seen.item.place != place;
                if moves {
                    seen.item = Item::new(entity, place, seen.item.bounds, seen.item.flat);
                }
                // The mesh around a lamp stands for its light, which goes on and off.
                seen.stands = probed && !lights.has(entity) && !*mover;
                // A marked wall already casts and reflects as a box. Its unmarked children do not.
                seen.moving = tracing && !seen.stands && !lights.has(entity) && !blocks.has(entity);
                // A mirrored thing has to be told of in every picture.
                let other = is_made || cfg!(debug_assertions) && place.basis.determinant() < 0.;
                flash = if flashes { self::flash(world, entity) } else { None };
                // It rests only from the second picture in the same place, so whoever is on its way is not asked.
                if !moves && !other && !self.is_unseen && flash.is_none() && globals.rests(entity) {
                    seen.rest = rest;
                }
            }
            let Some(seen) = &self.seen[index] else { continue };
            let (contact, stands, moving) = (seen.contact, seen.stands, seen.moving);
            let owner = self.items.len();
            self.items.push(seen.item);
            for (nth, part) in seen.parts.iter().enumerate() {
                let group = &mut self.groups[part.group];
                let (color, custom) = flash.map_or((part.color, part.custom), |flash| lit(part, group.flash, flash));
                if group.next.is_empty() {
                    group.first = (index, nth);
                }
                if (stands || moving) && !group.glass {
                    let copy =
                        Instance { transform: seen.item.place * part.place, color: part.color, custom: part.custom };
                    self.still.add(
                        entity,
                        (part.group, &group.mesh, &group.material, group.shadow),
                        copy,
                        moving,
                        tracing && map.is_some(),
                    );
                }
                // A cutout's supporting card is not a solid wall. Use the real material
                // of each part so a camera fade cannot remove a pier from the water.
                if contact.is_some() && !group.glass && !group.has_holes() {
                    self.waters.obstacle(&group.mesh, seen.item.place * part.place);
                }
                let transform = seen.item.place * part.place;
                group.owners.push(owner);
                group.next.push(Instance { transform, color, custom });
                if let Some(look) = &part.look {
                    faded.push(((index, nth), (look.clone(), left, group.mesh.clone(), owner, transform)));
                }
            }
        }
        self.described = described;
        self.dress(world, places, weight, figures, library, [hides, flashes]);
        for (known, lacks) in self.shared.values_mut() {
            for (color, mut fault) in std::mem::take(lacks) {
                fault.cause += ", and no other model with this `look` has it";
                self.faults.push(fault);
                known.insert(color);
            }
        }
        self.commit(exact, library, (world, map), selective, channels);
        self.sweep();
        let rooms = cull_rooms.then(|| self.rooms(world, map, places, weight)).flatten();
        self.scene.set_rooms(rooms);
        let mut changed = None;
        if probed {
            let meshes = self.still.commit(&mut self.scene, |i| self.groups[i].node);
            changed = meshes.filter(|_| !tracing).or(self.still.moved(world, places, weight));
        } else {
            self.still.clear(&mut self.scene);
        }
        self.veil(faded, exact, library);
        let now = scenery::Now {
            world,
            map,
            sky,
            water: None,
            places,
            weight,
            library,
            hides,
            has_land,
            selective,
            channels,
        };
        self.waters.sync(&now, &mut self.scene, &mut self.items);
        self.trails.sync(world, places, weight, self.unseen, &mut self.scene);
        let lamp = self.shine(world, places, weight, hides, [probed, tracing]);
        self.faults.extend(self.still.watch(world, changed.or(lamp.filter(|_| !tracing))));
        let others = if painted { self.movers() } else { Vec::new() };
        let ground = scenery::Now { water: water.map(|_| &self.waters), ..now };
        self.scenery.sync(&ground, &mut self.scene, &mut self.items, &mut self.faults, &others, exact);
        let blockers = (cull_hidden && map.is_some()).then(|| self.blockers(world));
        self.scene.set_blockers(blockers);
        if water.is_some() {
            self.waters.shore(&now, &mut self.scene, self.scenery.stones(), &mut self.faults);
        }
        self.backdrop.sync(&now, &self.items, &self.scenery, &mut self.scene, &mut self.faults);
    }

    /// The boxes around all parts of whatever has [`Fades`].
    fn roofs(&mut self, world: &World, places: &Places, weight: f64, library: &Library) -> Roofs {
        let mut all = Roofs::default();
        self.over.clear();
        if self.fading.is_none() || world.first::<Fades>().is_none() {
            return all;
        }
        let described = std::mem::take(&mut self.described);
        let made = described.iter().map(|(entity, mesh)| (*entity, mesh, true));
        let (mut globals, fades) = (places.of(world, weight), world.reading());
        for (entity, mesh, is_made) in world.all::<Mesh>().map(|(entity, mesh)| (entity, mesh, false)).chain(made) {
            let (holder, one) = if let Some(seen) = self.resting(world, (entity, is_made)) {
                let Some((holder, _)) = seen.rest.and_then(|rest| rest.holder) else { continue };
                (holder, seen.item.around)
            } else {
                let Some((holder, _)) = veil::holder(world, fades, entity) else { continue };
                let bounds = self.box_of(entity, mesh, library);
                (holder, self.around_of(entity, globals.global(entity), bounds))
            };
            if one.is_finite() {
                all.add(holder, one);
            }
        }
        self.described = described;
        for (holder, whole) in &all.boxes {
            let (Some((line, _)), Some(own)) = (self.fading, world.get::<Fades>(*holder)) else { continue };
            let left = line.left_of(*own, *whole);
            if own.above && left < 1. {
                // Feet can be a little below a floor, and somebody can stand on a flat roof.
                let (low, high) = (Vec3::new(0., 0.1, 0.), Vec3::new(0., 0.6, 0.));
                self.over.push((Aabb::new(whole.position - low, whole.size + high), left));
            }
        }
        all
    }

    /// How much is left of what stands at this place, if that is on a roof or in a storey that fades.
    fn over(&self, at: Vec3) -> f32 {
        self.over.iter().filter(|(whole, _)| whole.has_point(at)).fold(1., |least, (_, left)| left.min(least))
    }

    /// Whether it stands still, so that all that the last picture knew of it is still right.
    #[inline]
    fn rests(
        &self,
        world: &World,
        one: (Entity, bool),
        roofs: &Roofs,
        climate: &crate::materials::Climate<'_>,
    ) -> bool {
        let Some(seen) = self.resting(world, one) else { return false };
        let item = &seen.item;
        let is_whole = self.fading.is_none()
            || seen.rest.is_some_and(|rest| self.left(rest, (item.place, [item.bounds, item.around]), roofs) >= 0.995);
        is_whole && climate.rests(seen.weather.as_deref())
    }
    /// What a component describes changes with that component, and nobody asks about it here, so it never rests.
    #[inline]
    fn resting(&self, world: &World, (entity, is_made): (Entity, bool)) -> Option<&Seen> {
        let seen = self.seen.get(entity.index())?.as_ref()?;
        (!is_made && seen.rest.is_some() && seen.entity == entity && self.rest.is_same(world, entity)).then_some(seen)
    }

    /// How an entity may be in the way.
    fn way(
        &self,
        (world, places, weight): (&World, &Places, f64),
        figures: Reading<'_, Animator>,
        (entity, place): (Entity, Transform3D),
        mesh: &Mesh,
    ) -> rest::Way {
        let Some((_, [target, camera])) = self.fading else { return rest::Way::Never };
        if matches!(mesh, Mesh::Plane { .. }) || !place.is_finite() {
            return rest::Way::Never;
        }
        // Whoever has bones is somebody, with all that they hold.
        let (mut above, mut somebody) = (Some(entity), None);
        while let Some(one) = above {
            if one == target || one == camera {
                return rest::Way::Never;
            }
            if figures.has(one) {
                somebody = Some(one);
            }
            above = world.parent(one);
        }
        somebody.map_or(rest::Way::Thing, |one| rest::Way::Somebody(places.global(world, one, weight).origin))
    }

    /// How much is left of an entity that may be in the way: its place, its box before that, and the one around it.
    fn left(&self, rest: rest::Resting, (place, [bounds, around]): (Transform3D, [Aabb; 2]), roofs: &Roofs) -> f32 {
        let Some((line, _)) = self.fading else { return 1. };
        match rest.way {
            rest::Way::Never => return 1.,
            rest::Way::Somebody(at) => return self.over(at),
            rest::Way::Thing => {}
        }
        let own = line.left(place, bounds, around);
        if let Some((holder, how)) = rest.holder.filter(|_| !roofs.boxes.is_empty()) {
            return roofs.of(holder).map_or(1., |whole| {
                let left = line.left_of(how, whole);
                if how.above && line.is_in(whole) { left.min(own) } else { left }
            });
        }
        own.min(self.over(place.origin))
    }

    /// [`around`], which is known already of what stands where it stood in the picture before.
    fn around_of(&self, entity: Entity, place: Transform3D, bounds: Aabb) -> Aabb {
        let known = self.seen.get(entity.index()).and_then(Option::as_ref).map(|seen| &seen.item);
        let same = known.filter(|item| item.entity == entity && item.place == place && item.bounds == bounds);
        same.map_or_else(|| around(place, bounds), Item::around)
    }

    /// The box around a mesh, before its place.
    fn box_of(&mut self, entity: Entity, mesh: &Mesh, library: &Library) -> Aabb {
        let known = self.seen.get(entity.index()).and_then(Option::as_ref);
        if let Some(seen) = known.filter(|seen| seen.entity == entity && seen.mesh == *mesh) {
            return seen.item.bounds;
        }
        if let Mesh::Model { file, part } = mesh
            && !crate::made::is_made(file)
        {
            let pieces = self.model(file, part, library);
            return pieces
                .iter()
                .map(|piece| around(piece.place, piece.bounds))
                .reduce(Aabb::merge)
                .unwrap_or_default();
        }
        box_of(mesh, library)
    }

    /// Give everything that fades a material of its own, in the order of the entities.
    fn veil(&mut self, faded: Vec<Faded>, exact: bool, library: &Library) {
        let mut old = std::mem::take(&mut self.veils);
        if exact {
            // Two at the same distance are drawn in the order in which they have come.
            for veil in std::mem::take(&mut old).into_values() {
                self.scene.remove(veil.node);
            }
        }
        for (key, (look, left, mesh, owner, place)) in faded {
            let known = old.remove(&key).and_then(|veil| {
                if veil.look == look && veil.mesh.same(&mesh) {
                    return Some(veil);
                }
                self.scene.remove(veil.node);
                None
            });
            let mut veil = known.unwrap_or_else(|| {
                let material = Rich::veil(&look, left, library);
                let node = self.scene.add(Node {
                    transform: place,
                    shadow: Shadow::Off,
                    upright_normals: true,
                    ..Node::from(mesh.clone()).material(material.clone())
                });
                Veil { look, left, mesh, material, node, owner, place }
            });
            if veil.left != left {
                Rich::fade(&veil.material, &veil.look, left, library);
            }
            if veil.place != place {
                self.scene[veil.node].transform = place;
            }
            (veil.left, veil.owner, veil.place) = (left, owner, place);
            self.veils.insert(key, veil);
        }
        for veil in old.into_values() {
            self.scene.remove(veil.node);
        }
    }

    /// The nodes of all that moves, with the boxes around them.
    fn movers(&self) -> Vec<(NodeId, Aabb)> {
        let around = |owner: usize| self.items.get(owner).map(Item::around);
        let figures = self.figures.values().filter_map(|one| Some((one.node?, around(one.owner)?)));
        let groups = self.groups.iter().filter(|group| group.apart & 1 > 0 && !group.glass).filter_map(|group| {
            let all = group.owners.iter().filter_map(|owner| around(*owner)).reduce(Aabb::merge);
            Some((group.node?, all?))
        });
        figures.chain(groups).collect()
    }

    /// Give every entity with bones its figure, in its pose.
    fn dress(
        &mut self,
        world: &World,
        places: &Places,
        weight: f64,
        figures: &[(Entity, Shown)],
        library: &Library,
        [hides, flashes]: [bool; 2],
    ) {
        let mut old = std::mem::take(&mut self.figures);
        for (entity, shown) in figures {
            let Some(animator) = world.get::<Animator>(*entity) else { continue };
            let place = places.global(world, *entity, weight);
            if hides && hidden(world, *entity) || !place.is_finite() {
                continue;
            }
            // Somebody with bones cannot fade.
            if self.over(place.origin) < 0.5 {
                continue;
            }
            let (material, look) = (world.get::<Material>(*entity), world.get::<Look>(*entity));
            let bending = bending(animator, library);
            let fits = |known: &Dressed| {
                known.model == animator.model
                    && known.bending == bending
                    && known.material.as_ref() == material
                    && known.look.as_ref() == look
            };
            // A discarded suit still owns a node, removed with the other departures below.
            let known = if old.get(entity).is_some_and(fits) {
                old.remove(entity)
            } else {
                self.tailor(&animator.model, bending, material, look, library)
            };
            let Some(mut dressed) = known else { continue };
            if let Err(fault) = dressed.figure.pose(&shown.matrices, &shown.morphs) {
                self.faults.push(fault);
            }
            (dressed.owner, dressed.place) = (self.items.len(), place);
            dressed.unseen = self.unseen.is_some_and(|ends| belongs(world, *entity, ends));
            self.flash(&mut dressed, if flashes { flash(world, *entity) } else { None }, library);
            let thin = self.thin.filter(|(ends, left)| *left < 0.995 && belongs(world, *entity, *ends));
            self.thin(&mut dressed, thin.map(|(_, left)| left), library);
            self.items.push(Item::new(*entity, place, dressed.figure.bounds(), false));
            self.figures.insert(*entity, dressed);
        }
        for node in old.into_values().filter_map(|dressed| dressed.node) {
            self.scene.remove(node);
        }
    }
    fn tailor(
        &mut self,
        model: &str,
        bending: Bending,
        material: Option<&Material>,
        look: Option<&Look>,
        library: &Library,
    ) -> Option<Dressed> {
        let key = (model.to_owned(), bending);
        if !self.suits.contains_key(&key) {
            let made = figures::with_model(model, library, |file| {
                // Bones that only move what hangs on them, such as a coin that turns.
                if file.meshes.is_empty() && !file.animations.is_empty() {
                    return Ok(None);
                }
                let mut materials = soft_parts(file, library)?;
                // For what has none.
                materials.push(render::Material::new(Soft { alone: true, ..Soft::default() }));
                let (method, limit, twists) = bending;
                // A model without arms and legs has none, and neither has its rig.
                let more = if twists { twist::Palette::of(&Rig::of(file)) } else { None };
                let suit = match more {
                    Some(more) => models::skin_spread(file, &materials, more.joints(), &|at, ids, shares| {
                        more.spread(at, ids, shares);
                    })?,
                    None => models::skin_with(file, &materials, method, limit)?,
                };
                Ok(Some((suit, materials)))
            });
            let made = made.and_then(|made: Result<_, Fault>| {
                let named =
                    |fault: Fault| if fault.file.is_empty() { fault.at(format!("assets/{model}"), 0) } else { fault };
                made.map_err(|fault| self.faults.push(named(fault))).ok()?
            });
            self.suits.insert(key.clone(), made);
        }
        let worn = look.filter(|_| material.is_none()).and_then(|look| self.wear(model, look, library));
        if let Some((key, worn)) = worn.as_ref().filter(|(key, _)| !self.outfits.contains_key(key)) {
            let made = soft_parts(worn, library).map_err(|fault| self.faults.push(fault)).unwrap_or_default();
            self.outfits.insert(key.clone(), Arc::new(made));
        }
        let (suit, own) = self.suits.get(&key)?.as_ref()?;
        let figure = suit.figure();
        let mesh = figure.mesh();
        let dyes = worn.and_then(|(key, _)| self.outfits.get(&key).cloned());
        let outfit = dyes.as_ref().map(|outfit| {
            let other = |surface: &Surface| {
                let known = surface.material.as_ref()?;
                outfit.get(own.iter().position(|own| own.same(known))?).cloned()
            };
            mesh.surfaces().iter().map(other).collect()
        });
        let whole = material.map(|own| library.materials().whole(own).into_owned());
        Some(Dressed {
            model: key.0,
            bending,
            material: material.cloned(),
            clear: whole.as_ref().is_some_and(|own| is_clear(own, library)),
            whole,
            look: look.cloned(),
            outfit: outfit.unwrap_or_default(),
            dyes,
            flash: None,
            private: Vec::new(),
            thin: None,
            mesh,
            figure,
            node: None,
            owner: 0,
            place: Transform3D::IDENTITY,
            unseen: false,
        })
    }

    /// The nodes of all figures in the scene.
    pub(crate) fn dressed(&self) -> impl Iterator<Item = (Entity, NodeId, &Figure)> {
        self.figures.iter().filter_map(|(entity, one)| Some((*entity, one.node?, &one.figure)))
    }

    /// How they stand in this picture.
    pub(crate) fn poses(&self, shown: Vec<(Entity, Shown)>) -> HashMap<NodeId, Shown> {
        shown.into_iter().filter_map(|(entity, pose)| Some((self.figures.get(&entity)?.node?, pose))).collect()
    }

    /// The materials of a file in a look, and their name.
    fn wear(&mut self, file: &str, look: &Look, library: &Library) -> Option<(String, Arc<agentengine_assets::Model>)> {
        let key = dye::key(file, look);
        if let Some(known) = self.clothes.get(&key) {
            return Some((key, known.clone()));
        }
        let (worn, mut faults) = dye::wear(file, &*library.model(file)?, look, library);
        if look.shared {
            let (has, lacks) = self.shared.entry(dye::key("", look)).or_default();
            for color in look.colors.keys().filter(|color| !has.contains(*color)).cloned().collect::<Vec<_>>() {
                match faults.remove(&color) {
                    Some(fault) => drop(lacks.entry(color).or_insert(fault)),
                    None => {
                        lacks.remove(&color);
                        has.insert(color);
                    }
                }
            }
        } else {
            self.faults.extend(faults.into_values());
        }
        let worn = Arc::new(worn);
        self.clothes.insert(key.clone(), worn.clone());
        Some((key, worn))
    }

    /// Let a figure shine, or not any more. It has materials of its own meanwhile.
    fn flash(&mut self, one: &mut Dressed, flash: Option<[f32; 4]>, library: &Library) {
        if one.flash == flash {
            return;
        }
        one.flash = flash;
        let Some(flash) = flash else {
            if one.restore() {
                return;
            }
            one.private.clear();
            if let Some(node) = one.node {
                self.scene[node].surface_overrides.clone_from(&one.outfit);
                self.scene[node].material_override = one.whole.as_ref().map(|own| whole(own, library));
            }
            return;
        };
        let known = &one.private;
        let whole = one.whole.as_ref().map(|own| whole(own, library));
        let worn = one.mesh.surfaces().iter().enumerate().map(|(i, surface)| {
            let base = whole.as_ref().or(one.outfit.get(i).and_then(Option::as_ref)).or(surface.material.as_ref())?;
            shining(base, known.get(i).and_then(Option::as_ref), flash)
        });
        let worn: Vec<_> = worn.collect();
        if let Some(node) = one.node.filter(|_| known.is_empty()) {
            self.scene[node].surface_overrides.clone_from(&worn);
            self.scene[node].material_override = None;
        }
        one.private = worn;
    }

    /// Take so much of a figure away that `left` stays, or give it all back. It has materials of its own meanwhile.
    fn thin(&mut self, one: &mut Dressed, left: Option<f32>, library: &Library) {
        // What is clear already stays as it is.
        let left = left.filter(|_| !one.clear);
        if one.thin.is_none() && left.is_none() {
            return;
        }
        let known = one.thin.take().map(|(_, worn)| worn).unwrap_or_default();
        if let Some(left) = left {
            let (all, worn) = one.worn(library);
            let base = |i: usize| all.as_ref().or(worn.get(i).and_then(Option::as_ref));
            let worn = one.mesh.surfaces().iter().enumerate().map(|(i, surface)| {
                sieved(base(i).or(surface.material.as_ref())?, known.get(i).and_then(Option::as_ref), left)
            });
            one.thin = Some((left, worn.collect()));
        }
        let (material, worn) = one.worn(library);
        if let Some(node) = one.node {
            self.scene[node].material_override = material;
            self.scene[node].surface_overrides = worn;
        }
    }

    /// Files have changed.
    fn forget(&mut self) {
        let faults = std::mem::take(&mut self.faults);
        let distant = self.distant.take();
        let scene = if let Some(layer) = &distant {
            layer.retain(&mut self.scene);
            std::mem::take(&mut self.scene)
        } else {
            Scene::new()
        };
        // These were told for the picture that is made now.
        let (unseen, thin, fading, tick) = (self.unseen, self.thin, self.fading, self.scenery.tick);
        *self = Self { faults, distant, scene, unseen, thin, fading, ..Self::default() };
        self.scenery.tick = tick;
    }

    /// The name of one entity that is seen with this painted picture on it.
    pub(crate) fn who_shows(&self, world: &World, name: &str, texture: &Texture, library: &Library) -> Option<String> {
        let seen = |group: &&Group| !group.owners.is_empty() && shows(&group.material, |own| own.same(texture));
        if let Some(group) = self.groups.iter().find(seen) {
            return Some(world.label(self.items.get(*group.owners.first()?)?.entity));
        }
        let worn = |one: &Dressed| {
            let (whole, outfit) = one.worn(library);
            whole.iter().chain(outfit.iter().flatten()).any(|own| shows(own, |own| own.same(texture)))
        };
        if let Some((entity, _)) = self.figures.iter().find(|(_, one)| worn(one)) {
            return Some(world.label(*entity));
        }
        let name = format!("\"{}{name}\"", crate::paint::PREFIX);
        let says = |entity: Entity, own: &dyn agentengine_reflect::Reflect| {
            (!hidden(world, entity) && own.to_value().to_string().contains(&name)).then(|| world.label(entity))
        };
        let decal = world.all::<agentengine_land::Decal>().find_map(|(entity, own)| says(entity, own));
        decal.or_else(|| {
            let mut lands = world.all::<TerrainLook>();
            lands.find_map(|(entity, own)| says(entity, &crate::materials::of_terrain(own, library)))
        })
    }

    /// A file may be out of range for hours. Drop the copies and materials of its unused groups.
    fn departed(&mut self, world: &World) {
        for own in &mut self.seen {
            if let Some(seen) = own
                && !crate::made::has_mesh(world, seen.entity)
            {
                for part in &*seen.parts {
                    self.groups[part.group].users -= 1;
                }
                *own = None;
            }
        }
        if !self.groups.iter().any(|g| g.users == 0) {
            return;
        }
        self.sweep();
        let mut kept = 0;
        let mut next = Vec::with_capacity(self.groups.len());
        self.groups.retain(|g| {
            next.push(kept);
            if g.users == 0 {
                if let Some(id) = g.node {
                    self.scene.remove(id);
                }
                false
            } else {
                kept += 1;
                true
            }
        });
        for seen in self.seen.iter_mut().flatten() {
            for part in Arc::make_mut(&mut seen.parts) {
                part.group = next[part.group];
            }
        }
        self.spare.clear();
        self.stale.clear();
        self.holes.clear();
        self.keys.clear();
        self.keys.extend(self.groups.iter().enumerate().map(|(i, g)| (g.key.clone(), i)));
    }

    fn commit(
        &mut self,
        exact: bool,
        library: &Library,
        (world, map): (&World, Option<&agentengine_scene::Map>),
        selective: bool,
        channels: bool,
    ) {
        let mut front = Vec::new();
        if exact {
            let mut order: Vec<usize> = (0..self.groups.len()).filter(|i| !self.groups[*i].next.is_empty()).collect();
            order.sort_by_key(|i| self.groups[*i].first);
            let groups = order.iter().map(|i| self.groups[*i].node);
            let wanted: Vec<Option<NodeId>> = groups.chain(self.figures.values().map(|one| one.node)).collect();
            if map.is_none()
                && !wanted.iter().copied().eq(self.scene.roots().iter().take(wanted.len()).map(|node| Some(*node)))
            {
                // Rebuild the exact order in the same view. Replacing the whole scene
                // would allocate a new set of render targets, even for one footprint.
                self.scene.clear();
                self.lights.clear();
                self.contact = None;
                self.veils.clear();
                self.waters.forget();
                self.trails.forget();
                self.scenery.forget_nodes();
                self.backdrop.forget_nodes();
                self.still.forget_nodes();
                self.groups.iter_mut().for_each(|group| group.node = None);
                self.figures.values_mut().for_each(|one| one.node = None);
            }
            for i in order {
                self.groups[i].commit(&mut self.scene);
                if map.is_some() {
                    front.extend(self.groups[i].node);
                }
            }
        }
        for group in &mut self.groups {
            group.commit(&mut self.scene);
        }
        for (&entity, one) in &mut self.figures {
            // Check after dressing everyone. Another figure may have joined this very tick.
            if one.flash.is_none() && !one.private.is_empty() && !one.alone() {
                one.private.clear();
                if let Some(id) = one.node.filter(|_| one.thin.is_none()) {
                    self.scene[id].surface_overrides.clone_from(&one.outfit);
                }
            }
            let casts = one.whole.as_ref().is_none_or(|own| own.shadow);
            let shadow = if !casts {
                Shadow::Off
            } else if one.unseen {
                Shadow::Only
            } else {
                Shadow::On
            };
            let node = one.node.unwrap_or_else(|| {
                let (material_override, surface_overrides) = one.worn(library);
                self.scene.add(Node { shadow, material_override, surface_overrides, ..Node::from(one.mesh.clone()) })
            });
            one.node = Some(node);
            if let Some(map) = map {
                self.scene.set_cell(node, map.owner(entity).map(scenery::cell));
                if exact {
                    front.push(node);
                }
            }
            self.scene.set_reflected(node, !selective || !marked::<NoReflection>(world, entity));
            self.scene.set_lamp_mask(node, lamp_mask(world, entity, channels));
            if self.scene[node].transform != one.place {
                self.scene[node].transform = one.place;
            }
            if self.scene[node].shadow != shadow {
                self.scene[node].shadow = shadow;
            }
            let hides = one.unseen && !casts;
            if self.scene[node].visible == hides {
                self.scene[node].visible = !hides;
            }
        }
        if !front.is_empty()
            && let Err(fault) = self.scene.first(&front)
        {
            self.faults.push(fault);
        }
    }

    /// Gives back a lamp that has gone elsewhere and shines on the probes, although they take it for one that stands still.
    fn shine(
        &mut self,
        world: &World,
        places: &Places,
        weight: f64,
        hides: bool,
        [probed, tracing]: [bool; 2],
    ) -> Option<Entity> {
        let lamps: Vec<_> = world.all::<Light>().filter(|(entity, _)| !(hides && hidden(world, *entity))).collect();
        if !self.lights.iter().map(|(entity, ..)| *entity).eq(lamps.iter().map(|(entity, _)| *entity)) {
            for (_, node, _) in self.lights.drain(..) {
                self.scene.remove(node);
            }
            for (entity, _) in &lamps {
                self.lights.push((*entity, self.scene.add(render::Light::default()), None));
            }
        }
        let way = |light: &Light, place: &Transform3D| {
            (place.origin, light.range, light.spot.map(|angle| (angle, place.basis)))
        };
        let mut gone = None;
        let channels = world.first::<crate::LightChannels>().is_some();
        for ((entity, light), (_, node, known)) in lamps.iter().zip(&mut self.lights) {
            self.scene.set_lamp_mask(*node, lamp_mask(world, *entity, channels));
            let place = places.global(world, *entity, weight).orthonormalized();
            let left = self.over.iter().filter(|(whole, _)| whole.has_point(place.origin)).map(|(_, left)| *left);
            let light = Light { energy: light.energy * left.fold(1., f32::min), ..**light };
            let stands = probed && !scenery::is_mover(world, *entity);
            let moving = tracing && !stands;
            let now = Some((light, stands));
            if *known == now && self.scene[*node].transform == place && self.scene.probe_mover(*node) == moving {
                continue;
            }
            self.scene.set_probe_mover(*node, moving);
            let node = &mut self.scene[*node];
            if let Some((old, true)) = known
                && stands
                && way(old, &node.transform) != way(&light, &place)
                && probes::reaches(world, places, weight, place.origin, light.range, &self.still)
            {
                gone = Some(*entity);
            }
            *known = now;
            node.transform = place;
            node.layers = if stands || moving { 1 | probes::LAYER } else { 1 };
            node.casts = light.shadow.then(LampShadow::default);
            node.content = Content::Light(render::Light {
                color: light.color,
                energy: light.energy,
                range: f64::from(light.range.max(0.06)),
                spot: light.spot.map(|angle| Spot { shadow: false, angle: angle.clamp(1., 89.), attenuation: 0.6 }),
                ..Default::default()
            });
        }
        gone
    }

    /// Light from the selected parts of this mesh, including material overrides and a worn look.
    /// Use each part's own bounds. An unlit base and a bulb may be in a single model.
    pub(crate) fn emitters<'a>(
        &'a self,
        item: &'a Item,
        library: &'a Library,
    ) -> impl Iterator<Item = (Aabb, [f32; 3])> + 'a {
        let seen = self.seen.get(item.entity.index()).and_then(Option::as_ref).filter(|s| s.entity == item.entity);
        seen.into_iter().flat_map(|s| s.parts.iter()).filter_map(move |part| {
            let group = &self.groups[part.group];
            let skin = &group.key.skin;
            let light = if let Some((name, index)) = &skin.file {
                let model = self.clothes.get(name).cloned().or_else(|| library.model(name))?;
                surface::light(&still(&model, *index as usize))
            } else if group.glass || skin.bank.is_some() {
                return None;
            } else {
                // The original pigment, before a flash or a camera fade.
                [part.custom[2], part.custom[3], part.color.a]
            };
            if light == [0.; 3] {
                return None;
            }
            Some((around(item.place * part.place, group.mesh.bounds()), light))
        })
    }

    /// The lamps of the last picture, each as strong as it was there. One that is hidden is none.
    pub fn lamps(&self) -> impl Iterator<Item = (Entity, &Light)> {
        self.lights.iter().filter_map(|(entity, _, light)| Some((*entity, &light.as_ref()?.0)))
    }

    /// Everybody of these gets a layer of its own, from the second one on, for a picture without the rest.
    pub fn set_apart(&mut self, world: &World, all: &[Entity]) {
        if all.is_empty() && !std::mem::take(&mut self.is_apart) {
            return;
        }
        self.is_apart = !all.is_empty();
        let bits = |item: usize| {
            let own = |one: &Entity| crate::portrait::is_below(world, self.items[item].entity, *one);
            all.iter().enumerate().filter(|(_, one)| own(one)).fold(1, |bits, (i, _)| bits | 2 << i)
        };
        let figures = self.figures.values().filter_map(|one| Some((one.node?, bits(one.owner))));
        let of_group = |group: &Group| group.owners.iter().fold(1, |all, owner| all | bits(*owner));
        let groups = self.groups.iter().filter_map(|group| Some((group.node?, of_group(group))));
        for (node, layers) in figures.chain(groups).collect::<Vec<_>>() {
            if self.scene[node].layers != layers {
                self.scene[node].layers = layers;
            }
        }
    }

    /// Darken corners within this many metres. Zero strength is off.
    pub fn contact(&mut self, radius: f32, strength: f32) {
        if strength <= 0. {
            if let Some((node, ..)) = self.contact.take() {
                self.scene.remove(node);
            }
            return;
        }
        let wanted = [radius, strength];
        match &mut self.contact {
            Some((_, material, now)) => {
                if *now != wanted && material.set(Contact { radius, strength }).is_ok() {
                    *now = wanted;
                }
            }
            None => {
                let corners = [(-1., -1.), (3., -1.), (-1., 3.)].map(|(x, y)| Vec3::new(x, y, 0.));
                let Ok(mesh) = render::Mesh::single(Surface { positions: corners.into(), ..Surface::default() }) else {
                    return;
                };
                let material = render::Material::new(Contact { radius, strength });
                let node = self.scene.add(Node {
                    // It is always in the picture.
                    bounds: Some(Aabb::new(Vec3::splat(-1e6), Vec3::splat(2e6))),
                    priority: -1000,
                    shadow: Shadow::Off,
                    ..Node::from(mesh).material(material.clone())
                });
                self.contact = Some((node, material, wanted));
            }
        }
    }

    /// Before each picture: what is drawn for this eye and this many pixels.
    pub fn look(&mut self, eye: &crate::view::Eye, size: [u32; 2]) {
        self.scenery.look(eye, size, &mut self.scene);
        self.backdrop.look(eye, &mut self.scene);
    }

    /// Everything in the scene but large grounds, which would make the rest small.
    pub fn bounds(&self) -> Option<Aabb> {
        self.bounds_of(|_| true)
    }
    /// The same for those things whose box counts.
    pub fn bounds_of(&self, counts: impl Fn(&Aabb) -> bool) -> Option<Aabb> {
        let join = |all: Option<Aabb>, one: Aabb| Some(all.map_or(one, |all| all.merge(one)));
        let boxes = |flat| {
            let items = self.items.iter().filter(move |item| item.flat == flat);
            items.map(Item::around).filter(|one| counts(one))
        };
        let (things, grounds) = (boxes(false).fold(None, join), boxes(true));
        match things {
            None => grounds.fold(None, join),
            Some(things) => {
                // Up to the size of what stands on it, a ground belongs to the picture.
                let side = things.size.length().max(1.) * 1.6;
                Some(grounds.filter(|ground| ground.size.length() < side).fold(things, Aabb::merge))
            }
        }
    }

    /// Surface materials and their owners, so the probe rays can test imported cutouts.
    pub(crate) fn probe_materials(&self) -> impl Iterator<Item = (&[usize], &render::Mesh, &render::Material)> {
        self.groups.iter().map(|g| (g.owners.as_slice(), &g.mesh, &g.material))
    }

    /// The textures overlay visits a batch once, even when thousands of copies wear the same material.
    pub(crate) fn mesh_materials(&self, mut visit: impl FnMut(&[usize], &render::Material)) {
        for group in &self.groups {
            if !group.unseen && !group.owners.is_empty() {
                visit(&group.owners, &group.material);
            }
        }
        for veil in self.veils.values() {
            visit(&[veil.owner], &veil.material);
        }
        for figure in self.figures.values().filter(|f| !f.unseen) {
            let Some(node) = figure.node.and_then(|id| self.scene.get(id)) else { continue };
            for i in 0..figure.mesh.surfaces().len() {
                if let Some(material) = node.surface_material(&figure.mesh, i) {
                    visit(&[figure.owner], material);
                }
            }
        }
    }

    /// How many it has, also those that wait to be used again.
    #[cfg(test)]
    pub(crate) fn group_count(&self) -> usize {
        self.groups.len()
    }
    /// The programs on this entity's nodes after sync. A model can have one per surface, and a
    /// node can replace any of them. Which triangles are in the picture depends on the camera.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn shaders_of(&self, entity: Entity) -> Vec<&str> {
        let owns = |&i: &usize| self.items.get(i).is_some_and(|item| item.entity == entity);
        let mut nodes = Vec::new();
        nodes.extend(self.groups.iter().filter(|g| g.owners.iter().any(owns)).filter_map(|g| g.node));
        nodes.extend(self.veils.values().filter(|v| owns(&v.owner)).map(|v| v.node));
        nodes.extend(self.figures.get(&entity).and_then(|figure| figure.node));
        nodes.extend(self.waters.nodes_of(entity));
        self.scenery.nodes_of(entity, &mut |node| nodes.push(node));
        fn inspect<'a>(node: &'a Node, mesh: &'a render::Mesh, names: &mut BTreeSet<&'a str>) {
            for i in 0..mesh.surfaces().len() {
                let mut pass = node.surface_material(mesh, i);
                while let Some(material) = pass {
                    names.insert(material.shader());
                    pass = material.next_pass.as_deref();
                }
            }
        }
        let mut names = BTreeSet::new();
        for node in nodes.into_iter().filter_map(|id| self.scene.get(id)) {
            match &node.content {
                Content::Mesh(mesh) => inspect(node, mesh, &mut names),
                Content::MultiMesh(copies) => inspect(node, &copies.mesh, &mut names),
                Content::Assembly(parts) => {
                    for part in parts.slots().iter().flatten() {
                        inspect(node, &part.mesh, &mut names);
                    }
                }
                Content::Group | Content::Light(_) => {}
            }
        }
        names.into_iter().collect()
    }

    /// Every surface of the scene. Of what is scattered only what is near the eye of the last picture.
    pub fn surfaces(&self) -> Vec<Shell<'_>> {
        self.surfaces_near(self.scenery.eye)
    }
    /// The same with what is scattered near another place.
    pub fn surfaces_near(&self, at: Vec3) -> Vec<Shell<'_>> {
        self.shells(at, false, &|_| true)
    }
    /// The same with only those figures that are `wanted`, by their place in `items`. To bend one is slow.
    pub fn surfaces_with(&self, wanted: &dyn Fn(usize) -> bool) -> Vec<Shell<'_>> {
        self.shells(self.scenery.eye, false, wanted)
    }
    /// A roof between the camera and a player still stops light. Use the same opaque
    /// parts as the baker, independent of the camera used to inspect this place.
    pub(crate) fn probe_surfaces(&self, at: Vec3) -> Vec<Shell<'_>> {
        self.shells(at, true, &|_| true)
    }
    fn shells(&self, at: Vec3, still: bool, bent: &dyn Fn(usize) -> bool) -> Vec<Shell<'_>> {
        let mut all = Vec::new();
        for group in self.groups.iter().filter(|group| still || !group.unseen) {
            if group.owners.is_empty() {
                continue;
            }
            let surfaces = match &group.inspected {
                Some(cache) => match cache.get_or_init(|| models::page_surface(&group.mesh)) {
                    Ok(surface) => std::slice::from_ref(surface),
                    // The renderer reports the same missing or damaged page on upload.
                    Err(_) => continue,
                },
                None => group.mesh.surfaces(),
            };
            for (owner, copy) in group.owners.iter().zip(&group.next) {
                all.extend(surfaces.iter().map(|surface| Shell {
                    owner: *owner,
                    place: copy.transform,
                    points: Cow::Borrowed(&surface.positions),
                    surface,
                    glass: group.glass,
                }));
            }
        }
        if still {
            self.scenery.shells(at, &mut all);
            return all;
        }
        for veil in self.veils.values() {
            all.extend(veil.mesh.surfaces().iter().map(|surface| Shell {
                owner: veil.owner,
                place: veil.place,
                points: Cow::Borrowed(&surface.positions),
                surface,
                glass: true,
            }));
        }
        for one in self.figures.values().filter(|one| !one.unseen && bent(one.owner)) {
            let own = one.whole.as_ref().map(|_| one.clear);
            let glass = |surface: &Surface| surface.material.as_ref().is_some_and(|m| m.shader() == "soft_model_blend");
            all.extend(one.mesh.surfaces().iter().enumerate().map(|(i, surface)| Shell {
                owner: one.owner,
                place: one.place,
                points: one.mesh.points(i),
                surface,
                glass: own.unwrap_or_else(|| glass(surface)),
            }));
        }
        all.extend(self.waters.surfaces().map(|(owner, surface)| Shell {
            owner,
            place: self.items[owner].place,
            points: Cow::Borrowed(&surface.positions),
            surface,
            glass: true,
        }));
        self.scenery.shells(at, &mut all);
        all
    }

    /// An entity has other parts now. A game may change a number of a material in every tick, and that has to find
    /// a group again and not make one more.
    fn release(&mut self, parts: &[Part]) {
        for part in parts {
            let group = &mut self.groups[part.group];
            group.users -= 1;
            let skin = &group.key.skin;
            if group.users == 0 && (skin.rich.is_some() || skin.band.is_some() || skin.function.is_some()) {
                self.spare.push(part.group);
            }
            if group.users == 0 && (group.paged || matches!(group.key.form, Form::Made(..))) {
                self.stale.push(part.group);
            }
        }
    }

    /// Which meshes an entity consists of, with its bounds.
    fn arrange(
        &mut self,
        (entity, stationary): (Entity, bool),
        mesh: &Mesh,
        material: Option<&Material>,
        (look, sway, bank): (Option<&Look>, Option<&Sway>, Option<&TerrainLook>),
        place: Transform3D,
        library: &Library,
    ) -> (Arc<[Part]>, Aabb) {
        let named = material.map(|own| (library.materials(), own));
        let named = named.as_ref().map(|(all, own)| all.whole(own));
        let material = named.as_deref();
        let mut plain = Material::default();
        if let Mesh::Plane { .. } = mesh {
            plain.color = GROUND;
        }
        let own = material.unwrap_or(&plain);
        let painted = bank.and_then(|look| look.bank).is_some_and(|bank| bank.vertex_paint);
        // Explicit mesh materials and wind take precedence. Preserve cutouts and glass in mixed files.
        let bank = bank.filter(|_| material.is_none() && sway.is_none() && !self.is_fading).map(|look| {
            let skin = Skin {
                finish: Finish::Lit,
                polish: false,
                texture: None,
                normal: None,
                orm: None,
                file: None,
                band: None,
                rich: None,
                function: None,
                bank: Some(entity.index()),
            };
            let material = self.scenery.bank(look, library, self.skins.get(&skin));
            self.skins.insert(skin.clone(), material);
            skin
        });
        if let Mesh::Model { file, .. } = mesh
            && crate::made::is_made(file)
        {
            return self.arrange_made(entity, file, (own, sway, bank.as_ref()), place, library);
        }
        if let Mesh::Model { file, part } = mesh {
            let eligible = stationary
                && !self.is_fading
                && !self.waters.wet
                && sway.is_none()
                && bank.is_none()
                && look.is_none()
                && !is_clear(own, library)
                && own.cut == 0.
                && own.color.a == 1.
                && place.basis.determinant() > 0.;
            let pieces = if eligible { self.paged_model(file, part, library) } else { None }
                .unwrap_or_else(|| self.model(file, part, library));
            let worn = look.filter(|_| material.is_none()).and_then(|look| self.wear(file, look, library));
            let mut all: Option<Aabb> = None;
            let whole = pieces.iter().map(|piece| around(piece.place, piece.bounds)).reduce(|a, b| a.merge(b));
            let whole = whole.unwrap_or_default();
            let mut parts = Vec::with_capacity(pieces.len());
            for piece in pieces.iter() {
                let one = around(piece.place, piece.bounds);
                all = Some(all.map_or(one, |all| all.merge(one)));
                if let Some(skin) = bank.as_ref().filter(|_| piece.opaque) {
                    let form = if painted { self.painted(&piece.form, library) } else { piece.form.clone() };
                    let group = self.group(entity, form, piece.place, skin.clone(), (false, true), place, library);
                    parts.push(Part { group, place: piece.place, color: Color::WHITE, custom: [0.; 4], look: None });
                    continue;
                }
                // The material of the entity takes the place of all that the file has.
                let own = piece.own.as_ref().filter(|_| material.is_none());
                let leaves = own.zip(sway).and_then(|(own, sway)| {
                    let mut leaves = match &worn {
                        Some((_, worn)) => leaves(worn, own.file.1 as usize),
                        None => own.leaves.clone(),
                    }?;
                    if leaves.cut > 0. {
                        leaves.through = sway.through;
                    }
                    Some(leaves)
                });
                let own = own.filter(|_| leaves.is_none());
                parts.push(match own {
                    Some(own) => {
                        let file = worn.as_ref().map_or(own.file.clone(), |(key, _)| (key.clone(), own.file.1));
                        let file = Some(file);
                        let waterline = if self.waters.wet && piece.opaque {
                            self.meshes.get(&piece.form).and_then(|mesh| self.waters.line(mesh, place * piece.place))
                        } else {
                            None
                        };
                        let skin = Skin {
                            finish: Finish::Lit,
                            polish: false,
                            texture: None,
                            normal: None,
                            orm: None,
                            file,
                            band: waterline.map(|line| Box::new(crate::water::Band::new(line))),
                            rich: None,
                            function: None,
                            bank: None,
                        };
                        let group =
                            self.group(entity, own.form.clone(), piece.place, skin, (own.glass, true), place, library);
                        let worn = worn.as_ref().and_then(|(_, worn)| Some(still(worn, piece.material? as usize)));
                        let look = worn.as_ref().unwrap_or(&piece.look);
                        let wet =
                            (self.is_fading && waterline.is_some()).then(|| Material { waterline, ..look.clone() });
                        Part {
                            group,
                            place: piece.place,
                            color: Color::WHITE,
                            custom: [0.; 4],
                            look: self.faded(wet.as_ref().unwrap_or(look), look.finish.transparent(), None),
                        }
                    }
                    None => {
                        let worn = worn.as_ref().and_then(|(_, worn)| Some(still(worn, piece.material? as usize)));
                        let look = material.or(leaves.as_ref()).or(worn.as_ref()).unwrap_or(&piece.look);
                        let (foot, height) = (whole.position.y.into(), whole.size.y.into());
                        let wind = sway.map(|sway| (sway, surface::rise(piece.place, foot, height)));
                        self.part(entity, piece.form.clone(), piece.place, look, wind, place, library)
                    }
                });
            }
            return (parts.into(), all.unwrap_or_default());
        }
        let (kind, size) = extent(mesh);
        let side = |v: f32| if v.is_finite() { v.abs().max(1e-5) } else { 1e-5 };
        let size = Vec3::new(side(size.x), side(size.y), side(size.z));
        // From three sides, all sizes of a shape can share one mesh.
        let repeat = self.repeat(own);
        let (textured, repeat) = (repeat.is_some(), repeat.unwrap_or(1.));
        let bounds = Aabb::new(-size * 0.5, size);
        let unit = match kind {
            Kind::Rounded | Kind::Capsule | Kind::Torus => false,
            // A texture covers it once at any size.
            Kind::Screen => true,
            _ => !textured,
        };
        let (form, scale) = if unit {
            let scale = place.basis.get_scale().abs();
            let largest = f64::from(size.x.max(size.y).max(size.z) * scale.x.max(scale.y).max(scale.z));
            let level = largest.log2().ceil().clamp(-3., 12.) as i8;
            (Form::Unit(kind, level), size * (1. / 2f64.powi(level.into())))
        } else {
            let [a, b] = numbers(mesh);
            (Form::Exact(kind, [size.x, size.y + b, size.z, a, repeat].map(f32::to_bits)), Vec3::ONE)
        };
        if !self.meshes.contains_key(&form) {
            let made = match &form {
                Form::Unit(kind, level) => make(*kind, Vec3::splat(2f32.powi((*level).into())), [0.; 2], 1.),
                _ => make(kind, size, numbers(mesh), repeat.into()),
            };
            match made {
                Ok(made) => drop(self.meshes.insert(form.clone(), made)),
                Err(fault) => self.faults.push(fault),
            }
        }
        let scaled = Transform3D { basis: Basis::from_scale(scale), origin: Vec3::ZERO };
        if let Some(skin) = bank {
            let group = self.group(entity, form, scaled, skin, (false, true), place, library);
            let part = Part { group, place: scaled, color: Color::WHITE, custom: [0.; 4], look: None };
            return (Arc::new([part]), bounds);
        }
        let wind = sway.map(|sway| (sway, surface::rise(scaled, bounds.position.y.into(), bounds.size.y.into())));
        (Arc::new([self.part(entity, form, scaled, own, wind, place, library)]), bounds)
    }

    #[allow(clippy::too_many_arguments)]
    fn part(
        &mut self,
        entity: Entity,
        form: Form,
        offset: Transform3D,
        look: &Material,
        wind: Option<(&Sway, Vec4)>,
        place: Transform3D,
        library: &Library,
    ) -> Part {
        // How it weathers depends on its mesh, and all other meshes are made before this.
        if form == Form::Missing {
            self.missing();
        }
        let mut wet;
        let look = if self.waters.wet
            && look.waterline.is_none()
            && look.shader.is_none()
            && look.finish == Finish::Lit
            && look.cut == 0.
            && let Some(mesh) = self.meshes.get(&form)
            && let Some(line) = self.waters.line(mesh, place * offset)
        {
            wet = look.clone();
            wet.waterline = Some(line);
            &wet
        } else {
            look
        };
        let mut skin = Skin::of(look, wind, library);
        let glass = skin.is_clear();
        let weather = self.weather.current.filter(|w| w.applies(self.meshes.get(&form)));
        if let Some(weather) = weather {
            skin.rich = Some(Rich::weathered(look, weather));
            (skin.texture, skin.normal) = (None, None);
        }
        let group = self.group(entity, form, offset, skin, (glass, look.shadow), place, library);
        let (color, custom) = pigment(look);
        Part { group, place: offset, color, custom, look: self.faded(look, glass, weather) }
    }

    /// What the material of a veil needs to know, if there is to be one.
    fn faded(
        &self,
        look: &Material,
        glass: bool,
        weather: Option<crate::materials::Treatment>,
    ) -> Option<Arc<surface::Fading>> {
        (self.is_fading && !glass).then(|| Arc::new(surface::Fading::new(look, weather)))
    }

    /// The group of all copies that are drawn at once.
    #[allow(clippy::too_many_arguments)]
    fn group(
        &mut self,
        entity: Entity,
        form: Form,
        offset: Transform3D,
        skin: Skin,
        (glass, shadow): (bool, bool),
        place: Transform3D,
        library: &Library,
    ) -> usize {
        let mirrored = (place * offset).basis.determinant() < 0.;
        let (shadow, unseen) = (shadow && !glass, self.is_unseen);
        let heavy = self
            .meshes
            .get(&form)
            .is_some_and(|mesh| mesh.is_paged() || has_levels(&form, mesh) && triangles(mesh) >= HEAVY);
        let alone = (glass || mirrored || heavy).then_some(entity.index());
        let key = Key {
            cell: self.cell.clone(),
            form,
            skin,
            shadow,
            unseen,
            alone,
            apart: self.apart,
            lamp_mask: self.lamp_mask,
        };
        if let Some(&group) = self.keys.get(&key) {
            self.spare.retain(|spare| *spare != group);
            return group;
        }
        if key.skin.rich.is_some() || key.skin.band.is_some() || key.skin.function.is_some() {
            let like = |i: &usize| self.groups[*i].key.is_like(&key);
            if let Some(at) = self.spare.iter().position(like) {
                let index = self.spare.swap_remove(at);
                let group = &mut self.groups[index];
                if let Some(rich) = &key.skin.rich {
                    rich.update(&group.material, library);
                } else if let Some(band) = &key.skin.band {
                    band.update(&group.material);
                } else if let Some(own) = &key.skin.function
                    && let Some(before) = group.material.get::<Drawn>()
                {
                    let _ = group.material.set(Drawn { numbers: own.numbers(), ..before });
                    group.material.reach = own.reach().unwrap_or_default();
                }
                let old = std::mem::replace(&mut group.key, key.clone());
                self.keys.remove(&old);
                self.keys.insert(key, index);
                return index;
            }
        }
        let mesh = self.meshes.get(&key.form).cloned().unwrap_or_else(|| self.missing());
        let mesh = if key.skin.rich.as_ref().is_some_and(Rich::has_weather) {
            self.weather.masked(&mesh).unwrap_or_else(|fault| {
                self.faults.push(fault);
                mesh
            })
        } else if key.skin.moves() && matches!(key.form, Form::Unit(..) | Form::Exact(..)) {
            // A box has points only in its corners, and nothing between them could bend.
            let finer = |form: &Form| shapes::finer(&mesh).map(|mesh| (form.clone(), mesh));
            if !self.finer.contains_key(&key.form) {
                match finer(&key.form) {
                    Ok((form, mesh)) => drop(self.finer.insert(form, mesh)),
                    Err(fault) => self.faults.push(fault),
                }
            }
            self.finer.get(&key.form).cloned().unwrap_or(mesh)
        } else {
            mesh
        };
        let mut material = self.skin(&key.skin, library);
        material.polish = key.skin.polish;
        let (owners, next) = (Vec::new(), Vec::new());
        let flash = match key.skin.finish {
            _ if key.skin.file.is_some() => Mix::Glow,
            Finish::Lit => Mix::Light,
            Finish::Glass | Finish::Tinted | Finish::Film | Finish::Unshaded => Mix::Color,
        };
        let (hole, first) = (self.holes.pop(), (0, 0));
        let index = hole.unwrap_or(self.groups.len());
        let levels = has_levels(&key.form, &mesh);
        self.keys.insert(key.clone(), index);
        let group = Group {
            blocker: blockers::interior(&key, &mesh, library),
            key,
            users: 0,
            previous_users: 0,
            live_copies: false,
            glass,
            flash,
            inspected: mesh.is_paged().then(Box::default),
            mesh,
            levels,
            paged: shows(&material, |own| matches!(own, render::Texture::Page(_))),
            material,
            shadow,
            unseen,
            node: None,
            owners,
            next,
            first,
            apart: self.apart,
        };
        match hole {
            Some(hole) => self.groups[hole] = group,
            None => self.groups.push(group),
        }
        index
    }

    fn skin(&mut self, skin: &Skin, library: &Library) -> render::Material {
        // One for each group, because its numbers may change with that.
        if let Some(rich) = &skin.rich {
            return rich.material(library);
        }
        if skin.function.is_some() {
            return skin.plain(library);
        }
        if let Some(band) = &skin.band {
            let mut dry = skin.clone();
            dry.band = None;
            return band.on_model(self.skin(&dry, library));
        }
        if let Some(known) = self.skins.get(skin) {
            return known.clone();
        }
        let from_file = skin.file.as_ref().and_then(|(file, i)| {
            // In a look, or as it is in the file.
            let file = self.clothes.get(file).cloned().or_else(|| library.model(file))?;
            let made = models::soft_material(&file, *i as usize, |path| Ok(library.texture(path)));
            made.map_err(|fault| self.faults.push(fault)).ok()
        });
        let made = match (from_file, skin.finish) {
            (Some(material), _) => material,
            (None, Finish::Glass | Finish::Tinted | Finish::Film) => render::Material::new(SoftGlass::default()),
            (None, _) => skin.plain(library),
        };
        self.skins.insert(skin.clone(), made.clone());
        made
    }

    /// A painted bank reads the original vertex alpha even on a model with no embedded material.
    /// Keep the plain mesh for the other users of the file, whose alpha has another meaning.
    fn painted(&mut self, form: &Form, library: &Library) -> Form {
        let Form::Piece(file, i, j) = form else { return form.clone() };
        let whole = Form::Whole(file.clone(), *i, *j);
        if self.meshes.contains_key(&whole) {
            return whole;
        }
        if let Some(model) = library.model(file)
            && let Some(surface) = model.meshes.get(*i as usize).and_then(|mesh| mesh.surfaces.get(*j as usize))
        {
            match surface_mesh(&model, surface, true) {
                Ok(mesh) => {
                    self.meshes.insert(whole.clone(), mesh);
                    return whole;
                }
                Err(fault) => self.faults.push(fault.at(format!("assets/{file}"), 0)),
            }
        }
        form.clone()
    }

    /// The surfaces below one node of a model, or all of them.
    fn model(&mut self, file: &str, part: &str, library: &Library) -> Arc<Vec<Piece>> {
        let name = (file.to_owned(), part.to_owned());
        if let Some(known) = self.models.get(&name) {
            return known.clone();
        }
        let mut pieces = Vec::new();
        let model = library.model(file);
        if let Some(model) = &model {
            for (index, place) in shown_nodes(model, part) {
                let Some(mesh) = model.meshes.get(index as usize) else { continue };
                for (nth, surface) in mesh.surfaces.iter().enumerate() {
                    let form = Form::Piece(file.to_owned(), index, nth as u32);
                    if !self.meshes.contains_key(&form) {
                        match surface_mesh(model, surface, false) {
                            Ok(made) => drop(self.meshes.insert(form.clone(), made)),
                            Err(fault) => self.faults.push(fault.at(format!("assets/{file}"), 0)),
                        }
                    }
                    let own = surface.material.filter(|m| !is_plain(model, *m as usize)).map(|m| Own {
                        form: Form::Whole(file.to_owned(), index, nth as u32),
                        file: (file.to_owned(), m),
                        glass: model.finishes[m as usize].alpha == agentengine_assets::Alpha::Blend,
                        leaves: leaves(model, m as usize),
                    });
                    if let Some(own) = &own
                        && !self.meshes.contains_key(&own.form)
                        && let Ok(made) = surface_mesh(model, surface, true)
                    {
                        self.meshes.insert(own.form.clone(), made);
                    }
                    let look = surface.material.map(|m| still(model, m as usize)).unwrap_or_default();
                    let material = surface.material;
                    let opaque = material
                        .and_then(|m| model.finishes.get(m as usize))
                        .is_none_or(|finish| finish.alpha == agentengine_assets::Alpha::Opaque);
                    pieces.push(Piece { form, place, bounds: surface.bounds, look, material, opaque, own });
                }
            }
            if pieces.is_empty() {
                let names: Vec<&str> = model.nodes.iter().map(|node| node.name.as_str()).collect();
                self.faults.push(
                    Fault::new(format!("the model has no part `{part}` with a mesh"))
                        .at(format!("assets/{file}"), 0)
                        .fix(agentengine_reflect::closest(part, names.into_iter())),
                );
            }
        }
        if pieces.is_empty() {
            let (bounds, look) = made::missing();
            pieces.push(Piece {
                form: Form::Missing,
                place: Transform3D::IDENTITY,
                bounds,
                look,
                material: None,
                opaque: false,
                own: None,
            });
        }
        let pieces = Arc::new(pieces);
        self.models.insert(name, pieces.clone());
        pieces
    }
}

impl Key {
    /// Whether only numbers of the material differ.
    fn is_like(&self, other: &Self) -> bool {
        let rich = match (&self.skin.rich, &other.skin.rich) {
            (Some(a), Some(b)) => a.is_like(b),
            (None, None) => match (&self.skin.function, &other.skin.function) {
                (Some(a), Some(b)) => {
                    let pictures =
                        |skin: &Skin| (skin.finish, skin.texture.clone(), skin.normal.clone(), skin.orm.clone());
                    a.name == b.name && pictures(&self.skin) == pictures(&other.skin)
                }
                _ => self.skin.band.is_some() && other.skin.band.is_some() && self.skin.file == other.skin.file,
            },
            _ => false,
        };
        rich && self.cell == other.cell
            && self.skin.polish == other.skin.polish
            && self.lamp_mask == other.lamp_mask
            && (&self.form, self.shadow, self.alone, self.unseen, self.apart)
                == (&other.form, other.shadow, other.alone, other.unseen, other.apart)
    }
}

impl Group {
    /// What lies behind it can be seen through it, although it is solid.
    fn has_holes(&self) -> bool {
        self.key.skin.has_holes() || functions::is_cutout(&self.material)
    }
    fn commit(&mut self, scene: &mut Scene) {
        let same_users = std::mem::replace(&mut self.previous_users, self.users) == self.users;
        if self.next.is_empty() {
            if let Some(node) = self.node.take() {
                self.live_copies |= self.key.cell.is_some() && same_users && self.users > 0;
                scene.remove(node);
            }
            return;
        }
        let single = self.next.len() == 1 && (self.levels || self.next[0].transform.basis.determinant() < 0.);
        let place = if single { self.next[0].transform } else { Transform3D::IDENTITY };
        let copies =
            if single { vec![Instance { transform: Transform3D::IDENTITY, ..self.next[0] }] } else { Vec::new() };
        let copies = if single { &copies } else { &self.next };
        // The node does not know how large its copies are.
        let largest = |copy: &Instance| {
            copy.transform.basis.get_scale().to_array().into_iter().fold(0., |a: f32, b| a.max(b.abs()))
        };
        let bias = if self.levels && !single { copies.iter().map(largest).fold(0., f32::max).into() } else { 1. };
        if let Some(node) = self.node {
            let worn = |scene: &Scene| scene[node].material_override.as_ref().map(|own| own.reach);
            if worn(scene).is_some_and(|reach| reach != self.material.reach) {
                scene[node].material_override = Some(self.material.clone());
            }
            let old = &scene[node];
            if old.transform == place
                && old.lod_bias == bias
                && matches!(&old.content, Content::MultiMesh(m) if m.instances == *copies)
            {
                return;
            }
            // Once the copies move, keep them in each view's editable rows.
            // Waiting for a fresh upload of the cell each tick can starve it.
            if self.key.cell.is_some()
                && !self.live_copies
                && let Content::MultiMesh(m) = &old.content
                && (same_users || m.instances.len() == copies.len())
                && m.instances != *copies
            {
                self.live_copies = true;
                scene.set_live_copies(node, true);
            }
            let node = &mut scene[node];
            (node.transform, node.lod_bias) = (place, bias);
            if let Content::MultiMesh(m) = &mut node.content {
                m.instances.clone_from(copies);
            }
            return;
        }
        let node = scene.add(Node {
            transform: place,
            lod_bias: bias,
            shadow: match (self.shadow, self.unseen) {
                (false, _) => Shadow::Off,
                (true, true) => Shadow::Only,
                (true, false) => Shadow::On,
            },
            visible: self.shadow || !self.unseen,
            upright_normals: true,
            ..Node::from(MultiMesh::new(self.mesh.clone(), copies.clone())).material(self.material.clone())
        });
        scene.set_reflected(node, self.apart & OMIT_REFLECTION == 0);
        scene.set_lamp_mask(node, self.key.lamp_mask);
        scene.set_cell(node, self.key.cell.clone());
        if self.live_copies {
            scene.set_live_copies(node, true);
        }
        self.node = Some(node);
    }
}

/// The look of a surface in a file, for a model that stands still, as far as an entity can say the same.
fn still(file: &agentengine_assets::Model, i: usize) -> Material {
    let Some(m) = file.materials.get(i) else { return Material::default() };
    let none = agentengine_assets::Finish::default();
    let finish = file.finishes.get(i).unwrap_or(&none);
    // Light in a file is linear and can be stronger than a color.
    let (emission, energy) = finish.emission.map_or((m.color, m.glow), |light| {
        let strength = light.into_iter().fold(1., f32::max);
        let [r, g, b] = light.map(|part| part / strength);
        (Color::new(r, g, b, 1.).linear_to_srgb(), strength)
    });
    Material {
        color: m.color,
        metallic: m.metallic,
        roughness: m.roughness,
        emission,
        energy,
        finish: match finish.alpha {
            agentengine_assets::Alpha::Blend => Finish::Glass,
            _ if finish.unlit => Finish::Unshaded,
            _ => Finish::Lit,
        },
        texture: m.image.clone(),
        normal: m.normal_map.as_ref().map(|(file, _)| file.clone()),
        ..Material::default()
    }
}

/// The same for a surface with holes or two sides, as leaves have. Nothing if too much of it would be missing.
fn leaves(file: &agentengine_assets::Model, i: usize) -> Option<Material> {
    let (from, finish) = (file.materials.get(i)?, file.finishes.get(i)?);
    let cut = match finish.alpha {
        agentengine_assets::Alpha::Mask(cut) => (cut / from.color.a.max(1e-3)).clamp(0.01, 1.),
        // No holes, but both sides.
        agentengine_assets::Alpha::Opaque if finish.double_sided => 0.001,
        agentengine_assets::Alpha::Opaque => 0.,
        agentengine_assets::Alpha::Blend => return None,
    };
    if finish.uv.is_some() || finish.occlusion_uv2 {
        return None;
    }
    // Without occlusion in the same picture nobody knows what its red says.
    let shade = finish.occlusion_image.as_ref().map(|(file, _)| file);
    let orm = finish.metallic_roughness_image.clone().filter(|file| Some(file) == shade);
    let still = still(file, i);
    Some(Material {
        roughness: if orm.is_some() { from.roughness * 0.6 } else { from.roughness },
        metallic: if finish.metallic_roughness_image.is_some() { 0. } else { from.metallic },
        orm,
        emission_texture: finish.emission_image.clone(),
        normal_strength: from.normal_map.as_ref().map_or(1., |(_, scale)| *scale),
        cut,
        ..still
    })
}

/// The material that somebody has given to a figure, for all of its parts.
fn whole(own: &Material, library: &Library) -> render::Material {
    let mut material = figure_material(own, library);
    material.polish = own.polish && own.finish == Finish::Lit && !is_clear(own, library);
    material
}

fn figure_material(own: &Material, library: &Library) -> render::Material {
    if own.finish == Finish::Glass {
        return render::Material::new(SoftGlass { tint: own.color });
    }
    if let Some(rich) = Rich::new(own, None) {
        return rich.figure(own, library);
    }
    let texture = |file: &Option<String>| file.as_ref().map_or(Texture::White, |file| library.texture(file));
    let light = own.emission.srgb_to_linear();
    let function = Called::of(own, library);
    let soft = Soft {
        unshaded: own.finish == Finish::Unshaded,
        normal_scale: if own.normal.is_some() { 1. } else { 0. },
        alone: true,
        albedo_texture: texture(&own.texture),
        normal_texture: texture(&own.normal),
        metal_texture: function.as_ref().map_or(Texture::White, |_| texture(&own.orm)),
        ..colors(own.color, [own.metallic, own.roughness], [light.r, light.g, light.b].map(|v| v * own.energy))
    };
    soft.with(function.as_ref())
}

fn colors(color: Color, [metallic, roughness]: [f32; 2], light: [f32; 3]) -> Soft {
    // The shader gets it as it is, because the alpha is no alpha.
    let tint = Color { a: light[2], ..color };
    Soft { tint, surface: Vec4::new(metallic, roughness, light[0], light[1]), ..Soft::default() }
}

/// Whether a material of a file is one that a [`Material`] can tell all about, see [`still`].
fn is_plain(file: &agentengine_assets::Model, i: usize) -> bool {
    file.finishes.get(i).is_none_or(|finish| {
        let (emission, unlit) = (finish.emission, finish.unlit);
        *finish == agentengine_assets::Finish { emission, unlit, ..agentengine_assets::Finish::default() }
    })
}

/// The materials of a figure under the same light as everything else.
fn soft_parts(file: &agentengine_assets::Model, library: &Library) -> Result<Vec<render::Material>, Fault> {
    (0..file.materials.len()).map(|i| soft_part(file, i, library)).collect()
}
fn soft_part(file: &agentengine_assets::Model, i: usize, library: &Library) -> Result<render::Material, Fault> {
    let (material, none) = (&file.materials[i], agentengine_assets::Finish::default());
    let finish = file.finishes.get(i).unwrap_or(&none);
    let texture = |file: Option<&String>| file.map_or(Texture::White, |file| library.texture(file));
    let simple = agentengine_assets::Finish {
        emission: finish.emission,
        metallic_roughness_image: finish.metallic_roughness_image.clone(),
        unlit: finish.unlit,
        ..agentengine_assets::Finish::default()
    };
    // Holes, glass and most images need more than the shader of all others.
    if *finish != simple {
        return models::soft_material(file, i, |path| Ok(library.texture(path)));
    }
    let shines = material.color.srgb_to_linear();
    let shines = finish.emission.unwrap_or([shines.r, shines.g, shines.b].map(|part| part * material.glow));
    Ok(render::Material::new(Soft {
        unshaded: finish.unlit,
        normal_scale: material.normal_map.as_ref().map_or(0., |(_, scale)| *scale),
        alone: true,
        albedo_texture: texture(material.image.as_ref()),
        normal_texture: texture(material.normal_map.as_ref().map(|(path, _)| path)),
        metal_texture: texture(finish.metallic_roughness_image.as_ref()),
        ..colors(material.color, [material.metallic, material.roughness], shines)
    }))
}

/// The color of a flash of an entity or of what it hangs on, in linear light, and how much of it is seen.
fn flash(world: &World, entity: Entity) -> Option<[f32; 4]> {
    let mut next = Some(entity);
    while let Some(one) = next {
        if let Some(flash) = world.get::<Flash>(one) {
            let color = flash.color.srgb_to_linear();
            return Some([color.r, color.g, color.b, flash.strength() * color.a]);
        }
        next = world.parent(one);
    }
    None
}

/// A color that goes over into that of a flash.
fn mixed(color: Color, [r, g, b, part]: [f32; 4]) -> Color {
    let to = Color::new(r, g, b, 1.).linear_to_srgb();
    let mix = |a: f32, b: f32| a + (b - a) * part;
    Color { r: mix(color.r, to.r), g: mix(color.g, to.g), b: mix(color.b, to.b), a: color.a }
}
/// Light of its own that takes the place of the color.
fn lighter(light: [f32; 3], [r, g, b, part]: [f32; 4]) -> [f32; 3] {
    [(light[0], r), (light[1], g), (light[2], b)].map(|(own, new)| own + (new - own) * part)
}
fn darker(color: Color, part: f32) -> Color {
    Color { r: color.r * (1. - part), g: color.g * (1. - part), b: color.b * (1. - part), a: color.a }
}

/// The color and the numbers of a copy in a flash.
fn lit(part: &Part, mix: Mix, flash: [f32; 4]) -> (Color, [f32; 4]) {
    let [metal, rough, red, green] = part.custom;
    match mix {
        Mix::Glow => {
            let [r, g, b] = lighter([0.; 3], flash);
            (darker(part.color, flash[3]), [r, g, b, 0.])
        }
        Mix::Color => (mixed(part.color, flash), part.custom),
        Mix::Light => {
            let [r, g, b] = lighter([red, green, part.color.a], flash);
            (Color { a: b, ..darker(part.color, flash[3]) }, [metal, rough, r, g])
        }
    }
}

/// A material of a figure in a flash, as a new one or written into one that it had before.
fn shining(base: &render::Material, known: Option<&render::Material>, flash: [f32; 4]) -> Option<render::Material> {
    let mut shining = flashed(base, known, flash)?;
    shining.reach = base.reach;
    Some(shining)
}
fn flashed(base: &render::Material, known: Option<&render::Material>, flash: [f32; 4]) -> Option<render::Material> {
    fn put<P: render::Params>(params: P, known: Option<&render::Material>) -> render::Material {
        match known {
            Some(known) if known.set(params.clone()).is_ok() => known.clone(),
            _ => render::Material::new(params),
        }
    }
    // The color and the light, which a surface function has too.
    let shone = |unshaded: bool, tint: Color, surface: Vec4| {
        if unshaded {
            return (Color { a: tint.a, ..mixed(tint, flash) }, surface);
        }
        let [r, g, b] = lighter([surface.z, surface.w, tint.a], flash);
        (Color { a: b, ..darker(tint, flash[3]) }, Vec4::new(surface.x, surface.y, r, g))
    };
    if let Some(own) = base.get::<Soft>() {
        let (tint, surface) = shone(own.unshaded, own.tint, own.surface);
        return Some(put(Soft { tint, surface, ..own }, known));
    }
    if let Some(own) = base.get::<Drawn>() {
        let (tint, surface) = shone(own.unshaded, own.tint, own.surface);
        let new = Drawn { tint, surface, ..own };
        return Some(match known {
            Some(known) if known.set(new.clone()).is_ok() => known.clone(),
            _ => render::Material::with_function(Function::named(base.shader())?, new),
        });
    }
    if let Some(own) = base.get::<SoftGlass>() {
        return Some(put(SoftGlass { tint: mixed(own.tint, flash) }, known));
    }
    macro_rules! rich {
        ($($look:ident)+) => {$(
            if let Some(own) = base.get::<models::$look>() {
                let light = own.emission.srgb_to_linear();
                let [r, g, b] = lighter([light.r, light.g, light.b], flash);
                let emission = Color::new(r, g, b, 1.).linear_to_srgb();
                return Some(put(models::$look { albedo: darker(own.albedo, flash[3]), emission, ..own }, known));
            }
        )+};
    }
    rich! { SoftLook SoftDoubleLook SoftCutLook SoftBlendLook }
    None
}

/// The same material with only a part of its pixels. What it cannot thin out stays as it is.
fn sieved(base: &render::Material, known: Option<&render::Material>, left: f32) -> Option<render::Material> {
    fn put<P: render::Params>(params: P, known: Option<&render::Material>) -> render::Material {
        match known {
            Some(known) if known.set(params.clone()).is_ok() => known.clone(),
            _ => render::Material::new(params),
        }
    }
    let gone = 1. - left;
    // Without its surface function.
    let plain = base.get::<Drawn>().map(|own| Soft {
        unshaded: own.unshaded,
        normal_scale: own.normal_scale,
        alone: own.alone,
        tint: own.tint,
        surface: own.surface,
        albedo_texture: own.albedo_texture,
        normal_texture: own.normal_texture,
        // What the second picture means only the function knew.
        metal_texture: Texture::White,
    });
    if let Some(own) = base.get::<Soft>().or(plain) {
        let light = Color::new(own.surface.z, own.surface.w, own.tint.a, 1.).linear_to_srgb();
        let look = models::SoftLook {
            albedo: Color { a: 1., ..own.tint },
            emission: light,
            uv_x: Vec4::new(1., 0., 0., gone),
            metallic: own.surface.x,
            roughness: own.surface.y,
            normal_scale: own.normal_scale,
            normal_enabled: own.normal_scale > 0.,
            unlit: own.unshaded,
            albedo_texture: own.albedo_texture,
            normal_texture: own.normal_texture,
            metal_texture: own.metal_texture,
            ..models::SoftLook::default()
        };
        return Some(put(look, known));
    }
    macro_rules! looks {
        ($($look:ident)+) => {$(
            if let Some(own) = base.get::<models::$look>() {
                let uv_x = Vec4 { w: gone, ..own.uv_x };
                return Some(put(models::$look { uv_x, ..own }, known));
            }
        )+};
    }
    looks! { SoftLook SoftDoubleLook SoftCutLook SoftBlendLook }
    Some(base.clone())
}

/// Whether an entity is a part of the first one and not of the second.
pub fn belongs(world: &World, entity: Entity, [whole, but]: [Entity; 2]) -> bool {
    let mut next = Some(entity);
    while let Some(one) = next {
        if one == whole || one == but {
            return one == whole;
        }
        next = world.parent(one);
    }
    false
}

/// Whether a texture of a material is such a one.
fn shows(material: &render::Material, is_it: impl Fn(&render::Texture) -> bool) -> bool {
    material.fields().iter().any(|(_, one)| matches!(one, render::Uniform::Texture(own) if is_it(own)))
}

pub fn hidden(world: &World, entity: Entity) -> bool {
    marked::<Hidden>(world, entity)
}

/// A renderer on its own normally uses the visibility layers for lights. Once a game
/// names channels, keep portrait and probe bits out of the local light calculation.
pub(crate) fn lamp_mask(world: &World, entity: Entity, channels: bool) -> Option<u32> {
    if !channels {
        return None;
    }
    let mut next = Some(entity);
    while let Some(id) = next {
        if let Some(group) = world.get::<crate::LightChannels>(id) {
            return Some(group.mask);
        }
        next = world.parent(id);
    }
    Some(u32::MAX)
}

pub(crate) fn marked<C: agentengine_world::Component>(world: &World, entity: Entity) -> bool {
    let mut next = Some(entity);
    while let Some(one) = next {
        if world.has::<C>(one) {
            return true;
        }
        next = world.parent(one);
    }
    false
}

/// The nodes of a model below the one with the name `part`, or all, that have a mesh. A part is drawn where the entity
/// is, not where it lies in the file.
fn shown_nodes(model: &agentengine_assets::Model, part: &str) -> Vec<(u32, Transform3D)> {
    let mut places: Vec<(Transform3D, bool)> = Vec::with_capacity(model.nodes.len());
    let mut all = Vec::new();
    for node in &model.nodes {
        let above = node.parent.and_then(|parent| places.get(parent as usize).copied());
        let named = node.name == part;
        let place = match above {
            _ if named && !part.is_empty() => Transform3D::IDENTITY,
            Some((above, _)) => above * node.transform,
            None => node.transform,
        };
        let shown = named || part.is_empty() || above.is_some_and(|(_, shown)| shown);
        places.push((place, shown));
        all.extend(node.mesh.filter(|_| shown && node.visible).map(|mesh| (mesh, place)));
    }
    all
}

/// The box around a mesh, before its place, for somebody who has no stage.
pub fn box_of(mesh: &Mesh, library: &Library) -> Aabb {
    let Mesh::Model { file, part } = mesh else {
        let (_, size) = extent(mesh);
        return Aabb::new(-size * 0.5, size);
    };
    if let Some(made) = Stage::made_box(file, library) {
        return made;
    }
    let Some(model) = library.model(file) else { return Aabb::default() };
    let all = shown_nodes(&model, part).into_iter();
    let all = all.filter_map(|(mesh, place)| Some(around(place, model.meshes.get(mesh as usize)?.bounds)));
    all.reduce(Aabb::merge).unwrap_or_default()
}

/// The kind of a shape and the sides of the box around it.
fn extent(mesh: &Mesh) -> (Kind, Vec3) {
    let round = |radius: f32, height: f32| Vec3::new(radius * 2., height, radius * 2.);
    match mesh {
        Mesh::Box { size } => (Kind::Box, *size),
        Mesh::RoundedBox { size, .. } => (Kind::Rounded, *size),
        Mesh::Ball { radius } => (Kind::Ball, Vec3::splat(radius * 2.)),
        Mesh::Capsule { radius, height } => (Kind::Capsule, round(*radius, height.max(radius * 2.))),
        Mesh::Cylinder { radius, height } => (Kind::Cylinder, round(*radius, *height)),
        Mesh::Cone { radius, height } => (Kind::Cone, round(*radius, *height)),
        Mesh::Torus { radius, thickness } => (Kind::Torus, round(radius + thickness, thickness * 2.)),
        Mesh::Plane { size } => (Kind::Plane, Vec3::new(size.x, 0., size.y)),
        Mesh::Screen { size } => (Kind::Screen, Vec3::new(size.x, size.y, 0.)),
        Mesh::Wedge { size } => (Kind::Wedge, *size),
        Mesh::Model { .. } => (Kind::Box, Vec3::ONE),
    }
}

/// What the box around it does not tell.
fn numbers(mesh: &Mesh) -> [f32; 2] {
    match mesh {
        Mesh::RoundedBox { radius, .. } => [*radius, 0.],
        Mesh::Torus { radius, thickness } => [*radius, *thickness],
        _ => [0.; 2],
    }
}

fn make(kind: Kind, size: Vec3, [a, b]: [f32; 2], repeat: f64) -> agentengine_core::Result<render::Mesh> {
    let (radius, height) = (size.x() * 0.5, size.y());
    match kind {
        Kind::Box => shapes::cuboid(size, repeat),
        Kind::Rounded => shapes::rounded(size, a.into(), repeat),
        Kind::Ball => shapes::ball(radius, repeat),
        Kind::Capsule => shapes::capsule(radius, height, repeat),
        Kind::Cylinder => shapes::cylinder(radius, height, repeat),
        Kind::Cone => shapes::cone(radius, height, repeat),
        Kind::Torus => shapes::torus(a.into(), b.into(), repeat),
        Kind::Plane => shapes::plane(Vec2::new(size.x, size.z), repeat),
        Kind::Screen => shapes::screen(Vec2::new(size.x, size.y)),
        Kind::Wedge => shapes::wedge(size, repeat),
    }
}

/// A surface with more triangles than this is worth a draw for each of its copies.
const HEAVY: usize = 2000;

fn triangles(mesh: &render::Mesh) -> usize {
    mesh.surfaces().iter().map(|surface| surface.indices.len() / 3).sum()
}

fn has_levels(form: &Form, mesh: &render::Mesh) -> bool {
    mesh.is_paged()
        || matches!(form, Form::Piece(..) | Form::Whole(..))
            && mesh.surfaces().iter().any(|surface| !surface.lods.is_empty())
}

pub fn surface_mesh(
    model: &agentengine_assets::Model,
    surface: &agentengine_assets::Surface,
    whole: bool,
) -> agentengine_core::Result<render::Mesh> {
    // The shader `soft` has another use for the alpha.
    let color =
        |c: [u8; 4]| Color::from_rgba8(c[0].into(), c[1].into(), c[2].into(), if whole { c[3].into() } else { 255 });
    let colors = model.colors(surface).into_iter().map(color);
    let positions = model.points(surface);
    let normals = model.directions(surface);
    let uv = model.uvs(surface);
    let indices = model.corners(surface.first_index, surface.indices);
    let tangents = tangents(&positions, &normals, &uv, &indices);
    let mut lods = Vec::new();
    let mut last = f32::INFINITY;
    for lod in &surface.lods {
        // No point of it is further off than one pixel, and most are off much less.
        let pixels = 1. / lod.edge.max(1e-6);
        if pixels < last && lod.indices > 0 {
            lods.push(render::Lod { pixels, indices: model.corners(lod.first_index, lod.indices) });
            last = pixels;
        }
    }
    render::Mesh::single(Surface {
        normals,
        tangents,
        colors: colors.collect(),
        uv,
        uv2: if whole { model.uvs2(surface) } else { Vec::new() },
        indices,
        lods,
        positions,
        ..Surface::default()
    })
}

/// Where the first side of a texture leads, for bumps.
fn tangents(points: &[Vec3], normals: &[Vec3], uv: &[Vec2], indices: &[u32]) -> Vec<Vec4> {
    if uv.len() != points.len() || normals.len() != points.len() {
        return Vec::new();
    }
    let mut sums = vec![(Vec3::ZERO, Vec3::ZERO); points.len()];
    for t in indices.chunks_exact(3) {
        let [a, b, c] = [t[0] as usize, t[1] as usize, t[2] as usize];
        let (e, f) = (points[b] - points[a], points[c] - points[a]);
        let (s, t) = (uv[b] - uv[a], uv[c] - uv[a]);
        let area = s.cross(t);
        if area.abs() < 1e-12 {
            continue;
        }
        let along = (e * t.y() - f * s.y()) / area;
        let across = (f * s.x() - e * t.x()) / area;
        for i in [a, b, c] {
            sums[i].0 += along;
            sums[i].1 += across;
        }
    }
    let make = |(normal, (along, across)): (&Vec3, &(Vec3, Vec3))| {
        let flat = *along - *normal * normal.dot(*along);
        let flat = if flat.length() < 1e-9 { normal.cross(Vec3::new(0.3, 0.5, 0.8)) } else { flat }.normalized();
        let side = if normal.cross(flat).dot(*across) < 0. { -1. } else { 1. };
        Vec4::new(flat.x, flat.y, flat.z, side)
    };
    normals.iter().zip(&sums).map(make).collect()
}

#[test]
fn light_channels_split_shared_meshes_and_follow_the_nearest_parent() {
    let mut world = World::new();
    let [room, a, b, bulb] = ["room", "a", "b", "bulb"].map(|name| world.spawn(name));
    world.attach(a, Some(room)).unwrap();
    world.attach(bulb, Some(room)).unwrap();
    world.with(a, Mesh::cube(1.)).with(b, Mesh::cube(1.)).with(bulb, Light::default());
    let mut stage = Stage::default();
    let library = Library::new(Default::default());
    let mut groups = |world: &World| {
        stage.sync((world, &crate::Sky::default()), &Places::default(), 1., &[], &library, true);
        let mut masks: Vec<_> = stage.groups.iter().filter(|g| g.node.is_some()).map(|g| g.key.lamp_mask).collect();
        masks.sort();
        masks
    };
    let one = crate::LightChannels { mask: 1 };
    let two = crate::LightChannels { mask: 2 };
    assert_eq!(groups(&world), [None]);
    world.with(room, two);
    assert_eq!(lamp_mask(&world, bulb, true), Some(2));
    assert_eq!(groups(&world), [Some(2), Some(u32::MAX)]);
    world.with(b, one).with(a, one);
    assert_eq!(groups(&world), [Some(1)]);
    world.remove::<crate::LightChannels>(a);
    assert_eq!(groups(&world), [Some(1), Some(2)]);
    world.remove::<crate::LightChannels>(b);
    world.remove::<crate::LightChannels>(room);
    assert_eq!(groups(&world), [None]);
}

#[test]
fn only_stationary_lamps_join_the_probe_layer_while_there_are_probes() {
    use crate::probes::Probes;
    let mut world = World::new();
    let [still, moving, grid] = ["still", "moving", "grid"].map(|name| world.spawn(name));
    for lamp in [still, moving] {
        world.insert(lamp, Light::lamp(Color::WHITE, 1., 2.));
    }
    world.insert(moving, probes::Movable);
    let mut stage = Stage::default();
    let library = Library::new(Default::default());
    for on in [false, true, false] {
        if on {
            world.insert(grid, Probes::default());
        } else {
            world.remove::<Probes>(grid);
        }
        stage.sync((&world, &crate::Sky::default()), &Places::default(), 1., &[], &library, true);
        assert_eq!(stage.lights.len(), 2);
        for (entity, node, _) in &stage.lights {
            assert_eq!(stage.scene[*node].layers & probes::LAYER != 0, on && *entity == still);
        }
    }
}

#[test]
fn a_model_that_stands_still_shines_as_its_file_says() {
    let plain: agentengine_assets::Material = serde_json::from_value(
        serde_json::json!({"name": "", "color": [1., 1., 1., 1.], "metallic": 0., "roughness": 1., "glow": 0.}),
    )
    .unwrap();
    let finish = |emission, unlit| agentengine_assets::Finish { emission, unlit, ..Default::default() };
    let mut file = agentengine_assets::Model::default();
    file.materials = vec![plain; 3];
    file.finishes = vec![finish(Some([4., 1., 0.]), false), finish(Some([0., 0.5, 0.]), true), finish(None, false)];
    let light = |i| {
        let look = still(&file, i);
        let color = look.emission.srgb_to_linear();
        ([color.r, color.g, color.b].map(|part| (part * look.energy * 100.).round() / 100.), look.finish)
    };
    assert_eq!(light(0), ([4., 1., 0.], Finish::Lit));
    assert_eq!(light(1), ([0., 0.5, 0.], Finish::Unshaded));
    assert_eq!(light(2).0, [0.; 3]);
}

#[test]
fn the_box_around_a_thing_follows_it() {
    use agentengine_world::Transform;
    let mut world = World::new();
    let (cart, load) = (world.spawn("cart"), world.spawn("load"));
    world.with(cart, Transform::default()).with(load, Transform::at(Vec3::UP)).with(load, Mesh::cube(1.));
    world.attach(load, Some(cart)).unwrap();
    let library = Library::new(std::env::temp_dir().join("no such folder"));
    let sync = |stage: &mut Stage, world: &World| {
        stage.sync((world, &crate::Sky::default()), &Places::default(), 1., &[], &library, false);
        stage.items.iter().map(|item| (item.entity, item.place, item.around())).collect::<Vec<_>>()
    };
    let mut kept = Stage::default();
    let mut check = |world: &World, center: Vec3, size: f32| {
        let seen = sync(&mut kept, world);
        assert_eq!(seen, sync(&mut Stage::default(), world));
        let [(_, _, own)] = seen[..] else { panic!("one thing") };
        assert!(own.get_center().distance_to(center) < 1e-4 && (own.size.x - size).abs() < 1e-3, "{own:?}");
    };
    check(&world, Vec3::UP, 1.);
    check(&world, Vec3::UP, 1.);
    world.get_mut::<Transform>(cart).unwrap().position.x = 3.;
    check(&world, Vec3::new(3., 1., 0.), 1.);
    world.with(load, Mesh::cube(3.));
    check(&world, Vec3::new(3., 1., 0.), 3.);
    world.get_mut::<Transform>(load).unwrap().scale = Vec3::splat(2.);
    check(&world, Vec3::new(3., 1., 0.), 6.);
    // Another one in the same place of the list.
    world.despawn(load);
    let next = world.spawn("next");
    world.with(next, Mesh::cube(1.));
    assert_eq!(next.index(), load.index());
    check(&world, Vec3::ZERO, 1.);
}

#[test]
fn what_changes_while_it_is_hidden_is_new_when_it_shows_again() {
    use agentengine_world::Transform;
    let mut world = World::new();
    let (door, other) = (world.spawn("door"), world.spawn("other"));
    world.with(door, Mesh::cube(1.)).with(other, Mesh::cube(1.));
    let library = Library::new(std::env::temp_dir().join("no such folder"));
    let sync = |stage: &mut Stage, world: &World| {
        stage.sync((world, &crate::Sky::default()), &Places::default(), 1., &[], &library, false);
        let told = |group: &Group| (group.key.form.clone(), group.next.clone());
        let mut told: Vec<_> = stage.groups.iter().filter(|group| !group.next.is_empty()).map(told).collect();
        told.sort_by_key(|(form, _)| format!("{form:?}"));
        (stage.items.iter().map(|item| (item.entity, item.bounds)).collect::<Vec<_>>(), told)
    };
    let mut kept = Stage::default();
    sync(&mut kept, &world);
    world.with(door, Hidden).with(door, Mesh::ball(3.));
    assert_eq!(sync(&mut kept, &world).0.len(), 1);
    // By now nothing says any more that a mesh has changed.
    sync(&mut kept, &world);
    world.remove::<Hidden>(door);
    assert_eq!(sync(&mut kept, &world), sync(&mut Stage::default(), &world));
    // The same for a thing that is nowhere for a while.
    world.with(door, Transform::at(Vec3::splat(f32::NAN))).with(door, Mesh::cube(5.));
    assert_eq!(sync(&mut kept, &world).0.len(), 1);
    sync(&mut kept, &world);
    world.with(door, Transform::default());
    assert_eq!(sync(&mut kept, &world), sync(&mut Stage::default(), &world));
}

#[cfg(not(feature = "packaged"))]
#[test]
fn each_way_of_bending_a_model_has_a_skin_and_a_change_leaves_no_node() -> Result<(), Fault> {
    use agentengine_animation::Poses;
    let root = tempfile::tempdir()?;
    let graphs = root.path().join("assets/animations");
    std::fs::create_dir_all(&graphs)?;
    std::fs::write(graphs.join("bend.toml"), "[figure]\nskin = 'mixed'\n[states.run]\nclip = 'run'")?;
    let library = Library::new(root.path().into());
    let mut world = World::new();
    let [one, two] = ["one", "two"].map(|name| world.spawn(name));
    world.with(one, Animator::playing("mannequin", "run"));
    world.with(two, Animator::with_graph("mannequin", "bend"));
    let mut stage = Stage::default();
    let sync = |stage: &mut Stage, world: &World| {
        let shown = Poses::current(world, &library.figures_of(world));
        stage.sync((world, &crate::Sky::default()), &Places::default(), 1., &shown, &library, false);
        assert!(stage.faults.is_empty(), "{:?}", stage.faults);
    };
    sync(&mut stage, &world);
    assert_eq!(stage.suits.len(), 2);
    let old = stage.figures[&one].node.unwrap();
    world.with(one, Animator::with_graph("mannequin", "bend"));
    sync(&mut stage, &world);
    assert_eq!(stage.suits.len(), 2);
    assert!(stage.scene.get(old).is_none());
    assert_ne!(stage.figures[&one].node, Some(old));

    // A graph that twists has 24 joints more, three for each half of an arm and a leg. A wrong number is a fault.
    std::fs::write(graphs.join("twist.toml"), "[figure]\ntwist = true\n[states.wave]\nclip = 'wave'")?;
    let library = Library::new(root.path().into());
    world.with(one, Animator::with_graph("mannequin", "twist"));
    let mut stage = Stage::default();
    let shown = Poses::current(&world, &library.figures_of(&world));
    stage.sync((&world, &crate::Sky::default()), &Places::default(), 1., &shown, &library, false);
    assert!(stage.faults.is_empty(), "{:?}", stage.faults);
    let joints = |twists| {
        let mut suits = stage.suits.iter().filter(|((_, bending), _)| bending.2 == twists);
        suits.next().and_then(|(_, suit)| Some(suit.as_ref()?.0.joints())).unwrap()
    };
    assert_eq!(joints(true), joints(false) + 24);
    Ok(())
}

#[test]
fn flashes_keep_a_private_outfit_until_a_second_figure_wears_it() {
    use agentengine_animation::Poses;
    let library = Library::new(Default::default());
    let mut world = World::new();
    let a = world.spawn("a");
    let dress = |world: &mut World, who| {
        world.with(who, Animator::playing("mannequin", "run")).with(who, Look::new().tint(Color::RED));
    };
    dress(&mut world, a);
    let mut kept = Stage::default();
    let sync = |stage: &mut Stage, world: &World| {
        let shown = Poses::current(world, &library.figures_of(world));
        stage.sync((world, &crate::Sky::default()), &Places::default(), 1., &shown, &library, false);
        assert!(stage.faults.is_empty(), "{:?}", stage.faults);
        stage.scene[stage.figures[&a].node.unwrap()].surface_overrides.clone()
    };
    let same = |a: &[Option<render::Material>], b: &[Option<render::Material>]| {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.as_ref().unwrap().same(b.as_ref().unwrap()))
    };
    let fields = |row: &[Option<render::Material>]| {
        row.iter().flatten().map(|m| format!("{:?}", m.fields())).collect::<Vec<_>>()
    };
    let on = Flash::new(Color::WHITE, 4);
    world.with(a, on);
    let first = sync(&mut kept, &world);
    assert!(!first.is_empty());
    let lit = fields(&first);
    for shine in [false, true, false] {
        if shine {
            world.with(a, on);
        } else {
            world.remove::<Flash>(a);
        }
        let now = sync(&mut kept, &world);
        assert!(same(&first, &now));
        assert_eq!(fields(&now) == lit, shine);
        assert_eq!(fields(&now), fields(&sync(&mut Stage::default(), &world)));
    }
    let b = world.spawn("b");
    dress(&mut world, b);
    let shared = sync(&mut kept, &world);
    let other = kept.figures[&b].node.unwrap();
    assert!(same(&shared, &kept.scene[other].surface_overrides));
    assert!(!same(&first, &shared));
    let before = fields(&shared);
    world.with(a, on);
    assert_eq!(fields(&sync(&mut kept, &world)), lit);
    assert_eq!(fields(&kept.scene[other].surface_overrides), before);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_figure_that_fades_leaves_its_surface_function_for_the_plain_color() {
        let called = Called::named("lava");
        let soft = Soft { alone: true, surface: Vec4::new(0.2, 0.7, 0., 0.), tint: Color::RED, ..Soft::default() };
        let plain = soft.clone().with(None);
        let own = soft.with(Some(&called));
        assert_eq!((plain.shader(), own.shader()), ("soft", "surface/lava"));
        let [plain, own] = [plain, own].map(|base| sieved(&base, None, 0.4).unwrap());
        assert_eq!(own.shader(), "soft_model");
        assert_eq!(format!("{:?}", own.fields()), format!("{:?}", plain.fields()));
    }
}
