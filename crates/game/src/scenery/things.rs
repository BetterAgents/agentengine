//! Trees, stones and other things of a scatter in the scene of the renderer: one assembly, whose parts the graphics
//! card culls and draws with fewer corners the further away they are.
mod canopy;
pub(crate) mod distant;
use super::Now;
use crate::dye;
use crate::library::Library;
use crate::look::{Look, Material};
use crate::stage::{Item, Shell, around, surface_mesh};
use crate::surface::{self, Sway};
use crate::water::{Band, Wet, Wettable};
use agentengine_core::{Aabb, Color, Fault, Transform3D, Vec3, Vec4};
use agentengine_land::{FORMS, Grown, Palette, Plant, Scatter, Thing, form};
use agentengine_render::{
    self as render, Assembly, Instance, Lod, Node, NodeId, Part, Scene, Shadow, Surface, Texture, params,
};
use agentengine_world::Entity;
use canopy::Canopy;
use std::borrow::Cow;
use std::sync::Arc;

params! {
    struct Foliage("foliage") {
        eye: Vec3 = Vec3::ZERO,
        distance: f32 = 0.,
        wind: Vec4 = Vec4::ZERO,
        tint: Color = Color::WHITE,
        cover: Color = Color::TRANSPARENT,
        roughness: f32 = 0.9,
        metallic: f32 = 0.,
        bend: f32 = -1.,
        through: f32 = 0.35,
        faceted: bool = false,
        albedo_texture: Texture = white,
        heights: Texture = white,
    }
}

impl Wettable for Foliage {
    const WET: &'static str = "foliage_wet";
}

/// Keep one mesh per shape and water level, shared by all copies in the same pool.
#[derive(Default)]
struct Damp(Vec<(render::Mesh, Band, render::Mesh)>);

impl Damp {
    fn on(
        &mut self,
        mesh: &render::Mesh,
        line: agentengine_land::Waterline,
        look: Option<&Material>,
        library: &Library,
        materials: &mut Vec<render::Material>,
    ) -> Result<render::Mesh, Fault> {
        // A surface function stays as it is in the water too.
        if look.is_some_and(|look| look.shader.is_some()) {
            return Ok(mesh.clone());
        }
        let band = Band::new(line);
        if let Some((_, _, known)) = self.0.iter().find(|(old, key, _)| old.same(mesh) && *key == band) {
            return Ok(known.clone());
        }
        let mut surfaces = mesh.surfaces().to_vec();
        for surface in &mut surfaces {
            if let Some(look) = look {
                let mut painted = look.clone();
                painted.waterline = Some(line);
                surface.material = Some(crate::stage::coating(&painted, None, library));
            } else if let Some(base) = surface.material.as_ref().and_then(|m| m.get::<Foliage>()) {
                let wet = render::Material::new(Wet { base, band });
                surface.material = Some(wet.clone());
                materials.push(wet);
            }
        }
        let made = render::Mesh::new(surfaces)?;
        self.0.push((mesh.clone(), band, made.clone()));
        Ok(made)
    }
}

/// A shape that is copied: its surfaces with their places in it.
#[derive(Clone)]
struct Shape {
    pieces: Vec<(render::Mesh, Transform3D)>,
    bounds: Aabb,
}

struct Paint {
    color: Color,
    custom: [f32; 4],
    shadow: bool,
}

pub struct Wood {
    pub entity: Entity,
    pub(super) soil: Option<Box<crate::water::Soil>>,
    scatter: Scatter,
    natural: bool,
    /// To fit exposed roots to the local slope once, when making the instances.
    ground: Option<Arc<agentengine_land::Field>>,
    /// Other colors for its models.
    look: Option<Look>,
    /// An explicit material replaces the entire model, including its palette.
    source: Option<Material>,
    wind: Option<Sway>,
    /// Keep the request also if an unsupported finish falls back to the model.
    paint: Option<Paint>,
    hash: u64,
    library: u32,
    /// The ground, seen from the entity, so that both go together between two ticks.
    offset: Transform3D,
    place: Transform3D,
    shapes: Vec<Shape>,
    materials: Vec<render::Material>,
    sway: f32,
    things: Arc<Vec<Thing>>,
    bounds: Aabb,
    node: Option<NodeId>,
    pub(super) owner: usize,
}

/// A form of the engine as a mesh.
fn made(form: agentengine_land::Form, material: &render::Material) -> Result<Shape, Fault> {
    // The renderer sees a triangle from the front if its corners go with the clock.
    let turned =
        |level: &Vec<u32>| level.as_chunks::<3>().0.iter().flat_map(|[a, b, c]| [*a, *c, *b]).collect::<Vec<_>>();
    let mut last = f32::INFINITY;
    let mut lods = Vec::new();
    for (level, error) in form.levels.iter().zip(&form.errors).skip(1).take(3) {
        let pixels = 0.7 / error.max(1e-4);
        if pixels < last {
            lods.push(Lod { pixels, indices: turned(level) });
            last = pixels;
        }
    }
    let mesh = render::Mesh::single(Surface {
        positions: form.points,
        normals: form.normals,
        colors: form.colors,
        uv: form.uv,
        uv2: form.leaves,
        indices: turned(&form.levels[0]),
        lods,
        material: Some(material.clone()),
        ..Surface::default()
    })?;
    let bounds = mesh.bounds();
    Ok(Shape { pieces: vec![(mesh, Transform3D::IDENTITY)], bounds })
}

/// Materials on an imported model when no explicit material takes their place.
fn foliage(
    file: &str,
    model: &agentengine_assets::Model,
    look: &Foliage,
    wears: Option<&Look>,
    library: &Library,
    faults: &mut Vec<Fault>,
) -> (Vec<render::Material>, render::Material) {
    let worn = wears.map(|wears| {
        let (worn, wrong) = dye::wear(file, model, wears, library);
        // Of several models each takes what it has.
        faults.extend(wrong.into_values().filter(|_| !wears.shared));
        worn.materials
    });
    let own: Vec<render::Material> = worn
        .as_ref()
        .unwrap_or(&model.materials)
        .iter()
        .map(|m| {
            render::Material::new(Foliage {
                tint: Color { a: 1., ..m.color },
                roughness: m.roughness,
                metallic: m.metallic,
                albedo_texture: m.image.as_ref().map_or(Texture::White, |file| library.texture(file)),
                ..look.clone()
            })
        })
        .collect();
    let plain = render::Material::new(look.clone());
    (own, plain)
}

/// A model takes one finish over all its pieces. Each piece can have its own transform in the file.
fn loaded(
    file: &str,
    look: &Foliage,
    wears: Option<&Look>,
    paint: Option<(&Material, Option<&Sway>)>,
    materials: &mut Vec<render::Material>,
    library: &Library,
    faults: &mut Vec<Fault>,
) -> Option<Shape> {
    let model = library.model(file)?;
    let palette = paint.is_none().then(|| foliage(file, &model, look, wears, library, faults));
    let mut pieces = Vec::new();
    let mut bounds: Option<Aabb> = None;
    let mut places: Vec<Transform3D> = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        let above = node.parent.and_then(|parent| places.get(parent as usize).copied());
        let place = above.map_or(node.transform, |above| above * node.transform);
        places.push(place);
        let Some(mesh) = node.mesh.filter(|_| node.visible).and_then(|mesh| model.meshes.get(mesh as usize)) else {
            continue;
        };
        for surface in &mesh.surfaces {
            let one = around(place, surface.bounds);
            bounds = Some(bounds.map_or(one, |all| all.merge(one)));
            pieces.push((surface, place));
        }
    }
    let bounds = bounds?;
    let mut drawn = Vec::with_capacity(pieces.len());
    for (surface, place) in pieces {
        let material = match (&palette, paint) {
            (Some((own, plain)), _) => surface.material.and_then(|m| own.get(m as usize)).unwrap_or(plain).clone(),
            (_, Some((look, wind))) => {
                let wind = wind.map(|s| (s, surface::rise(place, bounds.position.y.into(), bounds.size.y.into())));
                crate::stage::coating(look, wind, library)
            }
            _ => continue,
        };
        let made = match surface_mesh(&model, surface, false) {
            Ok(mesh) => mesh,
            Err(fault) => {
                faults.push(fault.at(format!("assets/{file}"), 0));
                continue;
            }
        };
        let mut parts = made.surfaces().to_vec();
        for part in &mut parts {
            part.material = Some(material.clone());
            part.lods.truncate(3);
        }
        let Ok(made) = render::Mesh::new(parts) else { continue };
        drawn.push((made, place));
    }
    if let Some((own, plain)) = palette {
        materials.extend(own);
        materials.push(plain);
    }
    Some(Shape { pieces: drawn, bounds })
}

fn natural(scatter: &Scatter, now: &Now) -> bool {
    scatter.models.is_empty()
        && matches!(scatter.plant, Plant::Tree | Plant::Bush)
        && scatter.natural.or(now.sky.foliage) == Some(true)
}

impl Wood {
    pub fn new(
        entity: Entity,
        scatter: &Scatter,
        grown: &Grown<Vec<Thing>>,
        previous: &[Self],
        now: &Now,
        faults: &mut Vec<Fault>,
    ) -> Self {
        let library = now.library;
        let wears = now.world.get::<Look>(entity).cloned();
        let natural = natural(scatter, now);
        let theirs = if natural { canopy::palette(scatter.plant) } else { scatter.plant.palette() };
        let palette = Palette {
            shade: scatter.color.unwrap_or(theirs.shade),
            tops: scatter.tops.or(scatter.color.map(|own| own.lightened(0.25))).unwrap_or(theirs.tops),
            ..theirs
        };
        let from_files = !scatter.models.is_empty();
        let moves = scatter.plant != Plant::Rock && !from_files;
        let sway = scatter.sway.unwrap_or(if moves { 1. } else { 0. });
        let look = Foliage {
            distance: scatter.distance,
            cover: scatter.cover_color.with_alpha(scatter.cover.into()),
            through: scatter.through.unwrap_or(if moves { 0.35 } else { 0. }),
            roughness: if scatter.plant == Plant::Rock { 0.85 } else { 0.95 },
            faceted: scatter.faceted,
            ..Foliage::default()
        };
        let mut materials = Vec::new();
        let mut shapes = Vec::new();
        let source = crate::ground::scatter_material(now.world, entity, scatter);
        let wind = source.and_then(|_| now.world.get::<Sway>(entity));
        let whole = source.map(|own| library.materials().whole(own));
        let opaque = whole.as_deref().filter(|m| !crate::functions::is_clear(m, library));
        let paint = opaque.map(|look| {
            let (color, custom) = crate::stage::pigment(look);
            Paint { color, custom, shadow: look.shadow }
        });
        if from_files {
            for file in &scatter.models {
                // The library tells what is wrong with a file.
                let look = Foliage { bend: 0.04, ..look.clone() };
                let shape =
                    loaded(file, &look, wears.as_ref(), opaque.map(|m| (m, wind)), &mut materials, library, faults);
                shapes.push(shape.unwrap_or(Shape { pieces: Vec::new(), bounds: Aabb::default() }));
            }
        } else if natural
            && !grown.what.is_empty()
            && let Some(last) = previous.iter().find(|wood| {
                wood.natural && wood.entity == entity && !wood.shapes.is_empty() && wood.scatter == *scatter
            })
        {
            // New terrain or files can move the trees without changing the four shared meshes.
            shapes.clone_from(&last.shapes);
            materials.clone_from(&last.materials);
        } else if !natural || !grown.what.is_empty() {
            let material =
                if natural { render::Material::new(Canopy::new(&look)) } else { render::Material::new(look) };
            for nth in 0..FORMS {
                let form = if natural {
                    scatter.plant.natural_form(scatter.seed, nth, palette)
                } else {
                    form(scatter.plant, nth, palette)
                };
                match made(form, &material) {
                    Ok(shape) => shapes.push(shape),
                    Err(fault) => faults.push(fault),
                }
            }
            materials.push(material);
        }
        let soil = crate::water::Soil::new(now, entity, scatter, grown);
        // A paint layer reads red directly from the source mesh. Leave the vertex
        // colour alone there. The instance can still pick up its local ground tint.
        let paint_mask = opaque
            .and_then(|look| look.over.as_ref())
            .is_some_and(|over| over.amount > 0. && over.by == crate::LayerBy::Paint);
        if let Some(soil) = soil.as_ref().filter(|_| !paint_mask) {
            for shape in &mut shapes {
                for (mesh, within) in &mut shape.pieces {
                    soil.stain(mesh, *within, shape.bounds);
                }
            }
        }
        let things = grown.what.clone();
        let mut bounds: Option<Aabb> = None;
        for thing in things.iter() {
            let Some(shape) = shapes.get(thing.kind as usize) else { continue };
            let size = f64::from(thing.size);
            // Turned any way, a thing stays within this box.
            let reach = shape.bounds.size.x.max(shape.bounds.size.z).max(shape.bounds.size.y * 0.4) * thing.size;
            let low = thing.at + Vec3::new(-reach, shape.bounds.position.y * thing.size, -reach);
            let one = Aabb::new(low, Vec3::new(reach * 2., 0., reach * 2.) + Vec3::UP * (shape.bounds.size.y() * size));
            bounds = Some(bounds.map_or(one, |all| all.merge(one)));
        }
        Self {
            entity,
            scatter: scatter.clone(),
            soil,
            natural,
            ground: if natural { grown.ground.clone() } else { None },
            look: wears,
            source: source.cloned(),
            wind: wind.copied(),
            paint,
            hash: grown.hash,
            library: library.version(),
            offset: now.world.global(entity).affine_inverse() * grown.place,
            place: grown.place,
            shapes,
            materials,
            sway,
            things,
            bounds: bounds.unwrap_or_default(),
            node: None,
            owner: 0,
        }
    }
    pub fn fits(&self, entity: Entity, scatter: &Scatter, grown: &Grown<Vec<Thing>>, now: &Now) -> bool {
        self.entity == entity
            && self.hash == grown.hash
            && self.soil.as_ref().map(|s| s.key) == crate::water::Soil::key(now, entity, scatter, grown)
            && self.scatter == *scatter
            && self.natural == natural(scatter, now)
            && self.look.as_ref() == now.world.get::<Look>(entity)
            && self.source.as_ref() == crate::ground::scatter_material(now.world, entity, scatter)
            && (self.source.is_none() || self.wind.as_ref() == now.world.get::<Sway>(entity))
            && self.library == now.library.version()
    }

    pub fn sync(&mut self, now: &Now, scene: &mut Scene, items: &mut Vec<Item>, faults: &mut Vec<Fault>) {
        let place = now.place(self.entity) * self.offset;
        self.owner = items.len();
        items.push(Item::new(self.entity, place, self.bounds, false));
        self.place = place;
        if let Some(node) = self.node {
            if scene[node].transform != place {
                scene[node].transform = place;
            }
            return;
        }
        let mut parts = Vec::with_capacity(self.things.len());
        let source = self.soil.as_ref().and(self.source.as_ref());
        let look = source.map(|own| now.library.materials().whole(own));
        let water = now.water.filter(|_| {
            self.soil.is_some()
                && !crate::water::dry(source, now.library)
                && look.as_ref().is_none_or(|look| look.waterline.is_none())
        });
        let mut damp = Damp::default();
        self.materials.retain(|m| m.shader() != Foliage::WET);
        for thing in self.things.iter() {
            let Some(shape) = self.shapes.get(thing.kind as usize) else { continue };
            // Lighter or darker, and a little warmer or colder.
            let ([light, warm], variety) = (thing.chance, self.scatter.variety);
            let light = 1. + (light - 0.5) * 0.42 * variety;
            let warm = (warm - 0.5) * 0.36 * variety;
            let color = Color::new(light * (1. + warm), light, light * (1. - warm), 1.);
            let (color, custom) = match &self.paint {
                Some(p) => {
                    (Color::new(color.r * p.color.r, color.g * p.color.g, color.b * p.color.b, p.color.a), p.custom)
                }
                None if self.natural => {
                    let [x, z] = canopy::slope(self.ground.as_deref(), thing);
                    (color, [thing.chance[0], thing.size, x, z])
                }
                None => (color, [thing.chance[0], thing.size, self.sway, 0.]),
            };
            let color = self.soil.as_ref().map_or(color, |soil| soil.tint(thing, color));
            let own = thing.place();
            for (mesh, within) in &shape.pieces {
                let instance = Instance { transform: own * *within, color, custom };
                let mesh = if let Some(line) = water.and_then(|w| w.line(mesh, place * instance.transform)) {
                    damp.on(mesh, line, look.as_deref(), now.library, &mut self.materials).unwrap_or_else(|fault| {
                        faults.push(fault.fix("check the scattered model's surface and waterline"));
                        mesh.clone()
                    })
                } else {
                    mesh.clone()
                };
                parts.push(Part { mesh, instance });
            }
        }
        if parts.len() > Assembly::MAX {
            let cause = format!(
                "`{}` scatters {} parts of models, and {} is the most",
                now.world.label(self.entity),
                parts.len(),
                Assembly::MAX
            );
            faults.push(Fault::new(cause).fix("give it a smaller `density`, or models with fewer materials"));
            parts.truncate(Assembly::MAX);
        }
        let Ok(assembly) = Assembly::new(parts) else { return };
        self.node = Some(scene.add(Node {
            transform: place,
            shadow: if self.scatter.shadow && self.paint.as_ref().is_none_or(|p| p.shadow) {
                Shadow::On
            } else {
                Shadow::Off
            },
            // What the wind moves stays in its place for whoever looks past it.
            extra_cull_margin: if self.paint.is_some() {
                self.wind.map_or(0., |s| 1.5 * f64::from(s.amount))
            } else if self.natural {
                0.9
            } else if self.sway > 0. {
                0.6
            } else {
                0.
            },
            ..Node::from(assembly)
        }));
    }

    pub fn look(&self, eye: Vec3, wind: Vec4) {
        // A plant's stiffness changes how far it bends, never the speed at which a gust
        // travels to the next plant. Older settings had sway in the speed as well.
        let herbs = self.scatter.models.is_empty() && matches!(self.scatter.plant, Plant::Fern | Plant::Sedge);
        let wind = if self.natural {
            Vec4::new(wind.x, wind.y, wind.z, self.sway)
        } else if herbs || self.scatter.limits.habitat.is_some() {
            Vec4::new(wind.x, wind.y, wind.z, 1.)
        } else {
            // An explicit transmission setting can change the lighting on its own.
            let light = if self.scatter.through.is_some() { -1. } else { 0. };
            Vec4::new(wind.x * self.sway, wind.y * self.sway, wind.z, light)
        };
        for material in &self.materials {
            // Without a distance nobody asks where the eye is.
            let eye = if self.scatter.distance > 0. { eye } else { Vec3::ZERO };
            if material.shader() == Foliage::WET {
                if material.get::<Wet<Foliage>>().is_some_and(|m| m.base.eye != eye || m.base.wind != wind) {
                    let _ = material.edit::<Wet<Foliage>>(|m| (m.base.eye, m.base.wind) = (eye, wind));
                }
            } else if self.natural {
                if material.get::<Canopy>().is_some_and(|own| own.eye != eye || own.wind != wind) {
                    let _ = material.edit::<Canopy>(|own| (own.eye, own.wind) = (eye, wind));
                }
            } else if material.get::<Foliage>().is_some_and(|own| own.eye != eye || own.wind != wind) {
                // It has the type that it was made with.
                let _ = material.edit::<Foliage>(|own| (own.eye, own.wind) = (eye, wind));
            }
        }
    }
    pub fn node(&mut self) -> &mut Option<NodeId> {
        &mut self.node
    }
    pub(super) fn drawn(&self) -> Option<NodeId> {
        self.node
    }

    /// Those near a place, with as few corners as they have.
    pub fn shells<'a>(&'a self, near: Vec3, all: &mut Vec<Shell<'a>>) {
        const MOST: usize = 4000;
        let near = self.place.affine_inverse() * near;
        let far = self.things.iter().enumerate().map(|(i, thing)| ((thing.at - near).length(), i));
        let mut some: Vec<(f64, usize)> = far.filter(|(far, _)| *far < 150.).collect();
        if some.len() > MOST {
            some.select_nth_unstable_by(MOST, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            some.truncate(MOST);
            some.sort_unstable_by_key(|(_, i)| *i);
        }
        for thing in some.into_iter().map(|(_, i)| &self.things[i]) {
            let Some(shape) = self.shapes.get(thing.kind as usize) else { continue };
            let own = self.place * thing.place();
            for (mesh, within) in &shape.pieces {
                all.extend(mesh.surfaces().iter().map(|surface| Shell {
                    owner: self.owner,
                    place: own * *within,
                    points: Cow::Borrowed(&surface.positions),
                    surface,
                    glass: false,
                }));
            }
        }
    }
}
