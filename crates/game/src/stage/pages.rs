//! One material range keeps its page directory while the renderer owns the
//! streamed data. Copies of the same file can reuse the same allocation.
use super::{Arc, Form, HashMap, Library, Own, Piece, Stage, is_plain, render, shown_nodes, still};
use agentengine_assets::{Kind, Pieces};
use agentengine_core::Result;

type Parts = Arc<Vec<Piece>>;
pub(super) type Models = HashMap<(String, String), Option<Parts>>;

// Limit a single allocation even for an unusually large material. A page is
// never split. Each independent range can leave the upload cache on its own.
const BYTES: u64 = 16 << 20;

impl Stage {
    pub(super) fn paged_model(&mut self, file: &str, part: &str, library: &Library) -> Option<Parts> {
        let key = (file.to_string(), part.to_string());
        if let Some(known) = self.paged.get(&key) {
            return known.clone();
        }
        let made = self.read_pages(file, part, library).unwrap_or_else(|fault| {
            self.faults.push(fault);
            None
        });
        self.paged.insert(key, made.clone());
        made
    }

    fn read_pages(&mut self, file: &str, part: &str, library: &Library) -> Result<Option<Parts>> {
        let Some(path) = library.path(Kind::Model, file) else { return Ok(None) };
        let index = Pieces::path(&path);
        let Some(assets) = library.assets().filter(|a| a.contains(&index)) else { return Ok(None) };
        let (_, directory) = library.find::<Pieces>(&index)?;
        let model = &directory.model;
        let mut parts = Vec::new();
        for (node, (mesh, place)) in shown_nodes(model, part).into_iter().enumerate() {
            if place.basis.determinant() <= 0. {
                return Ok(None);
            }
            let pages = &directory.pages;
            let mut first = pages.partition_point(|p| p.mesh < mesh);
            while let Some(page) = pages.get(first).filter(|p| p.mesh == mesh) {
                let material = page.material;
                let mut bytes = 0;
                let mut end = first;
                for p in pages[first..].iter().take_while(|p| p.mesh == mesh && p.material == material) {
                    let next = u64::from(p.vertices) * 40 + u64::from(p.indices) * 4;
                    if end != first && bytes + next > BYTES {
                        break;
                    }
                    bytes += next;
                    end += 1;
                }
                let form = Form::Pages(path.clone(), node, first);
                let geometry = render::Mesh::from_pages(&assets, &path, &directory, first..end)?;
                let bounds = geometry.bounds();
                self.meshes.entry(form.clone()).or_insert(geometry);
                let own = material.filter(|i| !is_plain(model, *i as usize)).map(|i| {
                    // The directory contains all imported finishes. Keep them
                    // without pulling in the original vertex streams as well.
                    self.clothes.entry(index.clone()).or_insert_with(|| Arc::new(model.clone()));
                    Own { form: form.clone(), file: (index.clone(), i), glass: false, leaves: None }
                });
                let look = material.map(|i| still(model, i as usize)).unwrap_or_default();
                parts.push(Piece { form, place, bounds, look, material, opaque: true, own });
                first = end;
            }
        }
        // Fall back to the ordinary model's diagnostic for an unknown part.
        Ok((!parts.is_empty()).then(|| Arc::new(parts)))
    }
}
