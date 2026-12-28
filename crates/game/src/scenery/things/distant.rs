//! A map tile keeps the chosen trees, in the same places as the live scatter.
//! A file can leave the choice of a natural crown to the sky of the live world.
mod codec;
mod meshes;

use super::{Foliage, canopy};
use crate::library::Library;
use crate::look::{Look, Material};
use agentengine_core::{Color, Fault, Result, Transform3D, Vec3};
use agentengine_land::{Palette, Plant, Scatter, Thing, distant::keep};
use agentengine_reflect::Reflect;
use agentengine_render::{self as render, Instance, MultiMesh, Node, Shadow};
use agentengine_world::World;
use std::collections::BTreeMap;

#[derive(Default, Debug, PartialEq)]
pub(crate) struct Trees(Vec<Grove>);

#[derive(Debug, PartialEq)]
struct Grove {
    // Keep the whole basis of the ground. A rotated, stretched floor can shear a tree.
    place: Transform3D,
    style: Style,
    trees: Vec<Tree>,
}

#[derive(Debug, PartialEq)]
struct Tree {
    thing: Thing,
    slope: [f32; 2],
}

// Only the appearance survives cooking. No file entities or placement rules are needed at draw time.
#[derive(Clone, Debug, PartialEq, Reflect)]
struct Style {
    plant: Plant,
    seed: u32,
    natural: Option<bool>,
    color: Option<Color>,
    tops: Option<Color>,
    variety: f32,
    cover: Color,
    through: Option<f32>,
    faceted: bool,
    models: Option<Box<Models>>,
}

#[derive(Clone, Debug, PartialEq, Reflect)]
struct Models {
    files: Vec<String>,
    look: Option<Look>,
    paint: Option<Material>,
}

fn woody(plant: Plant) -> bool {
    matches!(plant, Plant::Tree | Plant::Pine | Plant::Birch | Plant::Palm | Plant::DeadTree | Plant::Bush)
}

impl Trees {
    pub fn collect(&mut self, world: &World, library: &Library, origin: Vec3, density: f32) -> Result<()> {
        if !origin.is_finite() {
            return Err(Fault::new("invalid origin for distant trees").fix("use a finite tile position"));
        }
        let mut land = library.land();
        let mut grounds = None;
        for (entity, scatter) in world.all::<Scatter>() {
            if !scatter.prefabs.is_empty() || !woody(scatter.plant) || crate::stage::hidden(world, entity) {
                continue;
            }
            let grounds = grounds.get_or_insert_with(|| land.grounds(world, library));
            let Some(grown) = land.things(world, entity, grounds, library) else { continue };
            let models = (!scatter.models.is_empty()).then(|| {
                Box::new(Models {
                    files: scatter.models.clone(),
                    look: world.get::<Look>(entity).cloned(),
                    paint: crate::ground::scatter_material(world, entity, scatter).cloned(),
                })
            });
            let style = Style {
                plant: scatter.plant,
                seed: scatter.seed,
                natural: scatter.natural,
                color: scatter.color,
                tops: scatter.tops,
                variety: scatter.variety,
                cover: scatter.cover_color.with_alpha(scatter.cover.into()),
                through: scatter.through,
                faceted: scatter.faceted,
                models,
            };
            let ground = grown.ground.as_deref().filter(|_| style.natural(true));
            let trees: Vec<_> = grown
                .what
                .iter()
                .filter(|one| keep(one, density))
                .map(|one| Tree { thing: *one, slope: canopy::slope(ground, one) })
                .collect();
            if !trees.is_empty() {
                self.0.push(Grove { place: grown.place.translated(-origin), style, trees });
            }
        }
        Ok(())
    }

    pub fn nodes(&self, library: &Library, natural: bool) -> Result<Vec<Node>> {
        // Combine like forms across all the files in the tile. Keep first occurrence order.
        let mut batches: Vec<(Style, BTreeMap<u32, Vec<Instance>>)> = Vec::new();
        for grove in &self.0 {
            let mut style = grove.style.clone();
            style.natural = Some(style.natural(natural));
            if style.natural == Some(false) {
                // In the ordinary forms the seed only affected placement.
                style.seed = 0;
            }
            let index = batches.iter().position(|(known, _)| *known == style).unwrap_or_else(|| {
                batches.push((style, BTreeMap::new()));
                batches.len() - 1
            });
            let (style, kinds) = &mut batches[index];
            for Tree { thing, slope } in &grove.trees {
                let [x, z] = if style.natural == Some(true) { *slope } else { [0.; 2] };
                let copy = Instance {
                    transform: grove.place * thing.place(),
                    color: variation(thing.chance, style.variety),
                    custom: [thing.chance[0], thing.size, x, z],
                };
                kinds.entry(thing.kind).or_default().push(copy);
            }
        }
        let mut nodes = Vec::new();
        for (style, kinds) in batches {
            let mut look = Foliage {
                cover: style.cover,
                through: style.through.unwrap_or(if style.models.is_some() { 0. } else { 0.35 }),
                roughness: 0.95,
                faceted: style.faceted,
                ..Foliage::default()
            };
            // As in Wood::look, explicit transmission changes the lighting even in still air.
            if style.through.is_some() {
                look.wind.w = -1.;
            }
            if let Some(models) = style.models {
                for (kind, copies) in kinds {
                    models.draw(kind, copies, &look, library, &mut nodes)?;
                }
                continue;
            }
            let seed = (style.natural == Some(true)).then_some(style.seed);
            let material = if seed.is_some() {
                render::Material::new(canopy::Canopy::new(&look))
            } else {
                render::Material::new(look)
            };
            let palette = style.palette(seed.is_some());
            for (kind, copies) in kinds {
                let mesh = meshes::generated(style.plant, seed, palette, kind)?;
                nodes.push(node(mesh, copies).material(material.clone()));
            }
        }
        Ok(nodes)
    }
}

impl Style {
    fn natural(&self, sky: bool) -> bool {
        self.models.is_none() && matches!(self.plant, Plant::Tree | Plant::Bush) && self.natural.unwrap_or(sky)
    }

    fn palette(&self, natural: bool) -> Palette {
        let own = if natural { canopy::palette(self.plant) } else { self.plant.palette() };
        Palette {
            shade: self.color.unwrap_or(own.shade),
            tops: self.tops.or_else(|| self.color.map(|color| color.lightened(0.25))).unwrap_or(own.tops),
            ..own
        }
    }
}

// The same two draws of chance as Wood::sync, before any model pigment.
fn variation([light, warm]: [f32; 2], variety: f32) -> Color {
    let light = 1. + (light - 0.5) * 0.42 * variety;
    let warm = (warm - 0.5) * 0.36 * variety;
    Color::new(light * (1. + warm), light, light * (1. - warm), 1.)
}

fn node(mesh: render::Mesh, copies: Vec<Instance>) -> Node {
    Node { shadow: Shadow::Off, ..Node::from(MultiMesh::new(mesh, copies)) }
}

#[cfg(test)]
mod tests;
