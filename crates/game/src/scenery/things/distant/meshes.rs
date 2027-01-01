//! Only the corners referenced by the last level have to reach the renderer.
use super::{Foliage, Library, Models, node};
use agentengine_core::{Fault, Result};
use agentengine_land::{FORMS, Palette, Plant, form};
use agentengine_render::{Instance, Mesh, Node, Surface};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

#[derive(PartialEq)]
struct Key {
    plant: Plant,
    seed: Option<u32>,
    palette: Palette,
    kind: u32,
}

/// Generated meshes depend on no files. Keep a bounded number across tiles and
/// both densities. Materials (including the leaf sheet) belong to the nodes.
pub(super) fn generated(plant: Plant, seed: Option<u32>, palette: Palette, kind: u32) -> Result<Mesh> {
    static SHAPES: Mutex<VecDeque<(Key, Arc<OnceLock<Result<Mesh>>>)>> = Mutex::new(VecDeque::new());
    let slot = {
        let mut forms = SHAPES.lock().unwrap_or_else(PoisonError::into_inner);
        let key = Key { plant, seed, palette, kind };
        let previous = forms.iter().position(|(own, _)| *own == key).and_then(|i| forms.remove(i));
        let slot = previous.map(|(_, slot)| slot).unwrap_or_default();
        forms.push_front((key, slot.clone()));
        // Room for a different seed in each of sixteen files.
        forms.truncate(16 * FORMS as usize);
        slot
    };
    slot.get_or_init(|| {
        let mut tree = match seed {
            Some(seed) => plant.natural_form(seed, kind, palette),
            None => form(plant, kind, palette),
        };
        let mut indices = tree
            .levels
            .pop()
            .ok_or_else(|| Fault::new(format!("missing crown for {plant:?}")).fix("give the plant a coarse form"))?;
        // The renderer wants clockwise triangles, like those in the live wood.
        for triangle in indices.chunks_exact_mut(3) {
            triangle.swap(1, 2);
        }
        coarse(&Surface {
            positions: tree.points,
            normals: tree.normals,
            colors: tree.colors,
            uv: tree.uv,
            uv2: tree.leaves,
            indices,
            ..Surface::default()
        })
    })
    .clone()
}

fn coarse(source: &Surface) -> Result<Mesh> {
    let level = source.lods.last().map_or(&source.indices, |last| &last.indices);
    let mut used = Vec::new();
    let mut remap = vec![u32::MAX; source.positions.len()];
    let indices = level
        .iter()
        .map(|&i| {
            let index = &mut remap[i as usize];
            if *index == u32::MAX {
                *index = used.len() as u32;
                used.push(i as usize);
            }
            *index
        })
        .collect();
    fn take<T: Copy>(source: &[T], used: &[usize]) -> Vec<T> {
        if source.is_empty() {
            return Vec::new();
        }
        used.iter().map(|&i| source[i]).collect()
    }
    Mesh::single(Surface {
        positions: take(&source.positions, &used),
        normals: take(&source.normals, &used),
        colors: take(&source.colors, &used),
        tangents: take(&source.tangents, &used),
        uv: take(&source.uv, &used),
        uv2: take(&source.uv2, &used),
        indices,
        material: source.material.clone(),
        ..Surface::default()
    })
}

impl Models {
    pub(super) fn draw(
        &self,
        kind: u32,
        mut copies: Vec<Instance>,
        look: &Foliage,
        library: &Library,
        nodes: &mut Vec<Node>,
    ) -> Result<()> {
        let file = &self.files[kind as usize];
        let whole = self.paint.as_ref().map(|own| library.materials().whole(own));
        let paint = whole.as_deref().filter(|m| !crate::functions::is_clear(m, library));
        let mut faults = Vec::new();
        let shape = super::super::loaded(
            file,
            look,
            self.look.as_ref(),
            paint.map(|m| (m, None)),
            &mut Vec::new(),
            library,
            &mut faults,
        );
        if let Some(fault) = faults.into_iter().next() {
            return Err(fault);
        }
        let shape = shape.ok_or_else(|| {
            Fault::new(format!("no visible mesh in distant tree model `{file}`"))
                .fix("check the model name and give it a visible surface")
        })?;
        if let Some(own) = paint {
            let (color, custom) = crate::stage::pigment(own);
            for copy in &mut copies {
                copy.color *= color;
                copy.custom = custom;
            }
        }
        for (piece, within) in shape.pieces {
            for surface in piece.surfaces() {
                let placed =
                    copies.iter().map(|&copy| Instance { transform: copy.transform * within, ..copy }).collect();
                nodes.push(node(coarse(surface)?, placed));
            }
        }
        Ok(())
    }
}
