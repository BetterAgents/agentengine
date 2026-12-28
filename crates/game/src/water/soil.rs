//! A terrain's visible bank and sediment on the feet of static scatter. The actual land is unchanged.
use super::Now;
use crate::stage::around;
use agentengine_core::{Aabb, Color, Transform3D, Vec3};
use agentengine_land::{Bank, Field, Ground, Grown, Plant, Scatter, Standing, TerrainLook, Thing};
use agentengine_reflect::{Reflect, StateHash};
use agentengine_render::Mesh;
use agentengine_world::Entity;
use std::sync::Arc;

pub(crate) fn bank(now: &Now<'_>, ground: &Ground, look: &mut TerrainLook) {
    if look.bank.is_none() && look.shore_to.is_none() {
        look.bank = shore(now, &ground.field, now.place(ground.entity));
    }
}

fn shore(now: &Now<'_>, field: &Field, place: Transform3D) -> Option<Bank> {
    let sheets = now.water?.contact.as_deref()?.levels.iter();
    let corner = Vec3::new(-field.size.x * 0.5, field.low, -field.size.y * 0.5);
    let size = Vec3::new(field.size.x, field.high - field.low, field.size.y);
    let bounds = around(place, Aabb::new(corner, size));
    // One terrain has one rectangular bank. Leave a round or oblique shore to the water shader.
    let mut best = 0.;
    let mut result = None;
    for sheet in sheets.filter(|level| !level.round && level.touches(bounds)) {
        let east = (sheet.place.basis * Vec3::RIGHT).abs();
        if east.x.min(east.z) > 0.001 {
            continue;
        }
        let area = sheet.half.x * sheet.half.y;
        if area > best {
            best = area;
            let line = sheet.line();
            result = Some(Bank {
                center: line.center,
                size: line.size,
                level: line.level,
                damp: line.damp,
                shore: line.damp * 1.5,
                vertex_paint: false,
            });
        }
    }
    result
}

/// A static obstacle remains solid even when its artist has opted out of the soil tint.
pub(crate) struct Soil {
    pub key: u64,
    coat: Option<Coat>,
}

struct Settings {
    key: u64,
    source: Option<(Entity, Option<Bank>)>,
}

struct Coat {
    field: Arc<Field>,
    terrain: Entity,
    place: Transform3D,
    look: TerrainLook,
    colors: [Color; 5],
}

fn blend(scatter: &Scatter, water: bool) -> bool {
    scatter.blend.unwrap_or(water)
}

impl Soil {
    fn settings(now: &Now<'_>, entity: Entity, scatter: &Scatter, grown: &Grown<Vec<Thing>>) -> Option<Settings> {
        if (scatter.models.is_empty() && scatter.plant != Plant::Rock) || scatter.sway.unwrap_or(0.) > 0. {
            return None;
        }
        let water = now.water.is_some();
        let source = grown.terrain.filter(|_| blend(scatter, water));
        if (!water && source.is_none())
            || now.world.has::<crate::Sway>(entity)
            || crate::scenery::is_mover(now.world, entity)
        {
            return None;
        }
        if let Some(material) = crate::ground::scatter_material(now.world, entity, scatter) {
            let whole = now.library.materials().whole(material);
            if whole.finish != crate::Finish::Lit || whole.cut > 0. {
                return None;
            }
        }
        let mut key = StateHash::new();
        // Even with ground tint disabled a moved sheet or a moved scatter can wet other copies.
        if let Some(sheets) = now.water.and_then(super::Waters::sheet_key) {
            key.word(sheets);
            now.place(entity).hash_state(&mut key);
            grown.place.hash_state(&mut key);
        }
        let Some(terrain) = source else { return Some(Settings { key: key.finish(), source: None }) };
        terrain.hash_state(&mut key);
        grown.place.hash_state(&mut key);
        let look = now.world.get::<TerrainLook>(terrain);
        if let Some(look) = look {
            look.hash_state(&mut key);
        }
        let bank = if look.is_some_and(|look| look.bank.is_some() || look.shore_to.is_some()) {
            look.and_then(|look| look.bank)
        } else {
            shore(now, grown.ground.as_ref()?, grown.place)
        };
        bank.hash_state(&mut key);
        Some(Settings { key: key.finish(), source: Some((terrain, bank)) })
    }

    pub fn key(now: &Now<'_>, entity: Entity, scatter: &Scatter, grown: &Grown<Vec<Thing>>) -> Option<u64> {
        Self::settings(now, entity, scatter, grown).map(|settings| settings.key)
    }

    pub fn new(now: &Now<'_>, entity: Entity, scatter: &Scatter, grown: &Grown<Vec<Thing>>) -> Option<Box<Self>> {
        let Settings { key, source } = Self::settings(now, entity, scatter, grown)?;
        let Some((terrain, bank)) = source else {
            return Some(Box::new(Self { key, coat: None }));
        };
        let field = grown.ground.clone()?;
        let mut look = now.world.get::<TerrainLook>(terrain).cloned().unwrap_or_default();
        look.bank = bank;
        let look = crate::materials::terrain_layers(look, now.library);
        let colors = look.layers().map(|layer| {
            let mean = layer.texture.as_ref().map_or(Color::WHITE, |file| now.library.mean(file));
            mean * layer.color.lerp(layer.second, 0.5)
        });
        let coat = Coat { terrain, field, place: grown.place, look, colors };
        Some(Box::new(Self { key, coat: Some(coat) }))
    }

    /// Darken the foot of each source shape once, preserving vertex alpha, paint and all distance levels.
    pub fn stain(&self, mesh: &mut Mesh, within: Transform3D, bounds: Aabb) {
        let Some(coat) = &self.coat else { return };
        let mut surfaces = mesh.surfaces().to_vec();
        let stain = coat.colors[0].lerp(coat.colors[2], 0.65);
        for surface in &mut surfaces {
            if surface.colors.is_empty() {
                surface.colors.resize(surface.positions.len(), Color::WHITE);
            }
            for (color, &position) in surface.colors.iter_mut().zip(&surface.positions) {
                let y = (within * position).y - bounds.position.y;
                let foot = (1. - y / (bounds.size.y * 0.42).max(0.001)).clamp(0., 1.);
                let tint = Color::WHITE.lerp(stain, f64::from(0.52 * foot * foot));
                *color *= tint.with_alpha(1.);
            }
        }
        if let Ok(stained) = Mesh::new(surfaces) {
            *mesh = stained;
        }
    }

    /// A little of the actual material at this root, especially on small pebbles.
    pub fn tint(&self, thing: &Thing, color: Color) -> Color {
        let Some(coat) = &self.coat else { return color };
        let Some(spot) = coat.field.surface(thing.at.x(), thing.at.z()) else { return color };
        let surface = Standing {
            entity: coat.terrain,
            at: coat.place * Vec3::new(thing.at.x, spot.height, thing.at.z),
            normal: (coat.place.basis.inverse().transposed() * spot.normal).normalized(),
            paint: spot.paint,
        };
        let sample = coat.look.sample(surface, 0.);
        let ground = coat
            .colors
            .into_iter()
            .zip(sample.weights)
            .fold(Color::ZERO, |sum, (color, weight)| sum + color * f64::from(weight));
        let amount = 0.16 / (1. + f64::from(thing.size));
        color * Color::WHITE.lerp(ground, amount).with_alpha(1.)
    }
}

#[test]
fn a_bare_height_field_gets_its_own_bank_and_stains_only_static_props() {
    use crate::library::Library;
    use crate::places::Places;
    use agentengine_core::Vec2;
    use agentengine_land::{Landform, Stamp, Terrain};
    use agentengine_render::Surface;
    use agentengine_world::{Transform, World};

    let folder = tempfile::tempdir().unwrap();
    let library = Library::new(folder.path().into());
    let mut world = World::new();
    let ground = world.spawn("rise");
    let terrain = Terrain {
        size: Vec2::splat(3.),
        cell: 0.1,
        kind: Landform::Flat,
        height: 0.,
        rough: 0.,
        stamps: vec![Stamp::Raise { at: Vec2::ZERO, height: 1., radius: 1.25 }],
        ..Terrain::default()
    };
    world.with(ground, terrain).with(ground, Transform::at(Vec3::UP * 5.));
    let rocks = world.spawn("rocks");
    let scatter = Scatter { plant: Plant::Rock, ..Scatter::default() };
    world.with(rocks, scatter.clone());
    world.attach(rocks, Some(ground)).unwrap();
    let water = world.spawn("water");
    world.with(water, crate::Water { contact: Some(true), ..crate::Water::default() });
    let places = Places::default();
    let grounds = library.land().grounds(&world, &library);
    let grown = library.land().things(&world, rocks, &grounds, &library).unwrap();
    let inspect = |world: &World, look: &mut TerrainLook, scatter: &Scatter| {
        let mut sheets = super::Waters::default();
        let water = sheets.resolve(world, &places, 1., &library, false).map(|_| &sheets);
        let now = Now {
            map: None,
            water,
            sky: &crate::Sky::default(),
            world,
            places: &places,
            weight: 1.,
            library: &library,
            hides: false,
            has_land: true,
            selective: false,
            channels: false,
        };
        bank(&now, &grounds.0[0], look);
        Soil::new(&now, rocks, scatter, &grown)
    };
    let mut look = TerrainLook::default();
    inspect(&world, &mut look, &scatter);
    assert_eq!(look.bank, None);
    world.with(water, Transform::at(Vec3::UP * 5.5));
    let soil = inspect(&world, &mut look, &scatter).unwrap();
    assert_eq!(look.bank.unwrap().level, 5.5);
    let mut mesh = Mesh::single(Surface {
        positions: vec![Vec3::ZERO, Vec3::RIGHT, Vec3::UP],
        colors: vec![Color::WHITE.with_alpha(0.6); 3],
        ..Surface::default()
    })
    .unwrap();
    let bounds = mesh.bounds();
    soil.stain(&mut mesh, Transform3D::IDENTITY, bounds);
    let colors = &mesh.surfaces()[0].colors;
    assert!(colors[0].r < colors[2].r && colors[0].a == 0.6);
    assert_eq!(colors[2], Color::WHITE.with_alpha(0.6));
    world.with(water, Transform::at(Vec3::UP * 5.25));
    let tree = Scatter { plant: Plant::Tree, ..scatter.clone() };
    assert!(inspect(&world, &mut look, &tree).is_none());
    assert_eq!(look.bank.unwrap().level, 5.5);
    world.with(rocks, crate::Sway::default());
    assert!(inspect(&world, &mut look, &scatter).is_none());
    world.remove::<crate::Sway>(rocks);
    world.get_mut::<crate::Water>(water).unwrap().contact = Some(false);
    assert!(inspect(&world, &mut look, &scatter).is_none());
    let blend = Scatter { blend: Some(true), ..scatter };
    assert!(inspect(&world, &mut look, &blend).unwrap().coat.is_some());
    world.get_mut::<crate::Water>(water).unwrap().contact = Some(true);
    let dry = Scatter { blend: Some(false), ..blend };
    assert!(inspect(&world, &mut look, &dry).unwrap().coat.is_none());
}
