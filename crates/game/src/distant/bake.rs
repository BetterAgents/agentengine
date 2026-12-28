//! Work entirely from a snapshot of file inputs, including the neighbours
//! responsible for a stamp or a clearing on this side of the boundary.
use super::{FarModel, Inputs, Library, Picture, Request, Result, Trees, Vec3, World};
use crate::look::far;
use agentengine_assets::{Stationary, far_model};
use agentengine_core::Color;
use agentengine_land::{TerrainLook, distant};

impl Inputs {
    pub(super) fn bake(&self, request: &Request) -> Result<Picture> {
        let mut world = self.files.world(&request.cells)?;
        world.set_margin(self.margin.clone());
        let tile = request.tile;
        let origin = tile.origin(self.files.cell_size());
        let library = Library::with(self.library.clone());
        crate::ground::settle_scenery(&mut world, &library, &self.scenes);
        let ground = terrain(&world, &library, origin, if tile.block { 8 } else { 32 })?;
        let limit = (tile.side(self.files.cell_size()) / 800.) as f32;
        let parts = far::collect(&world, &library, origin, &self.doors, limit)?;
        let surfaces: Vec<_> = parts.iter().map(|p| p.surface()).collect();
        let input = parts.iter().map(|p| p.edge).fold(0., f32::max);
        let mut walls = far_model("shells#colors", &surfaces, (limit - input).max(0.))?;
        // An input may already have discarded detail. The displacements of
        // two consecutive reductions add in the worst case.
        if let Some(model) = &mut walls {
            let total = f64::from(input) + f64::from(model.edge);
            model.edge = upper(total);
        }
        let mut trees = Trees::default();
        trees.collect(&world, &library, origin, if tile.block { 0.12 } else { 0.45 })?;
        if let Some(fault) = library.take_faults().into_iter().next() {
            return Err(fault);
        }
        Ok(Picture { ground, walls, trees })
    }
}

fn upper(n: f64) -> f32 {
    let rounded = n as f32;
    if f64::from(rounded) < n { rounded.next_up() } else { rounded }
}

fn terrain(world: &World, library: &Library, origin: Vec3, across: u32) -> Result<Option<FarModel>> {
    let grounds = library.land().grounds(world, library);
    let mut tiles = Vec::new();
    let mut error = 0_f64;
    for ground in &grounds.0 {
        if crate::stage::hidden(world, ground.entity) {
            continue;
        }
        let mut look = world
            .get::<TerrainLook>(ground.entity)
            .map(|look| crate::materials::of_terrain(look, library))
            .unwrap_or_default();
        let layers = look.layers();
        for (layer, color) in
            [&mut look.ground, &mut look.path, &mut look.shore, &mut look.cliff, &mut look.peak].into_iter().zip(layers)
        {
            if let Some(texture) = &color.texture {
                let mean = crate::materials::mean(texture, library);
                layer.color = Some(color.color * mean);
                layer.second = Some(color.second * mean);
            }
        }
        let stride = ground.field.columns.max(ground.field.rows).div_ceil(across).max(1);
        let mesh = distant::ground(ground, &look, stride)?;
        let mut place = ground.place;
        place.origin -= origin;
        error = error.max(f64::from(mesh.edge) * place.basis.column(1).length());
        tiles.push((world.label(ground.entity), place, mesh));
    }
    let surfaces: Vec<_> = tiles
        .iter()
        .map(|(name, place, mesh)| Stationary {
            name,
            material: "ground",
            color: Color::WHITE,
            transform: *place,
            positions: &mesh.positions,
            normals: &mesh.normals,
            colors: &mesh.colors,
            indices: &mesh.indices,
        })
        .collect();
    // Its grid already has its measured error. A second simplification
    // could remove a corner shared with a neighbour, or the bottom of a skirt.
    let mut model = far_model("ground#colors", &surfaces, 0.)?;
    if let Some(model) = &mut model {
        model.edge = upper(error);
    }
    Ok(model)
}
