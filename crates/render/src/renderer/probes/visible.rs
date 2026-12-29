//! Take the probe copies and lamps at the same time as the camera's draw list.
//! A held view may change grids, need the drawn fallback or outlive its scene
//! nodes. Keeping only the last atlas would be insufficient in all three cases.
use super::still::{counts, materials};
use crate::{Content, Material, Node, NodeId, Pose, Scene, View};
use std::{collections::HashMap, sync::Arc};

/// Cloning a Material normally shares subsequent edits. Keep the fields that
/// went into this picture, including material overrides on individual surfaces.
fn freeze(node: &Node) -> Node {
    let (content, mesh) = match &node.content {
        Content::Light(lamp) => return Node { layers: node.layers, casts: node.casts, ..Node::from(*lamp) },
        Content::Mesh(mesh) => (Content::Mesh(mesh.clone()), mesh),
        Content::MultiMesh(all) => (Content::MultiMesh(all.clone()), &all.mesh),
        _ => unreachable!("only probe meshes and lamps"),
    };
    let surface_overrides = (0..mesh.surfaces().len())
        .map(|i| {
            let m = node.surface_material(mesh, i)?;
            Some(Material::imported(m.shader(), m.fields()))
        })
        .collect();
    Node {
        content,
        surface_overrides,
        layers: node.layers,
        shadow: node.shadow,
        upright_normals: node.upright_normals,
        lod_bias: node.lod_bias,
        range: node.range,
        bounds: node.bounds,
        ..Default::default()
    }
}

struct Saved {
    node: Node,
    revision: u64,
    paints: Vec<u64>,
    moving: bool,
}

pub(in crate::renderer) struct Visible {
    camera: u32,
    order: Vec<(NodeId, Pose)>,
    rows: HashMap<NodeId, Arc<Saved>>,
}

impl Visible {
    pub(in crate::renderer) fn adopt(
        scene: &Scene,
        view: &View,
        old: Option<Arc<Self>>,
        drawn: impl Fn(NodeId) -> bool,
    ) -> Option<Arc<Self>> {
        let env = &view.environment;
        if !env.rays.is_some_and(|r| r.probes) {
            return None;
        }
        let layers = env.probes.as_ref()?.layers;
        let mut visible = Self { camera: view.layers, order: Vec::new(), rows: HashMap::new() };
        scene.visit(layers, |id, node, pose| {
            if !counts(node) && !matches!(node.content, Content::Light(_)) {
                return;
            }
            let Some(owner) = scene.probe_owner(id).or_else(|| (node.layers & view.layers != 0).then_some(id)) else {
                return;
            };
            if !drawn(owner) {
                return;
            }
            let revision = scene.revision(id).unwrap_or_default();
            let same = old.as_ref().and_then(|old| old.rows.get(&id)).filter(|row| {
                row.revision == revision && materials(node).map(Material::revision).eq(row.paints.iter().copied())
            });
            let row = same.cloned().unwrap_or_else(|| {
                Arc::new(Saved {
                    node: freeze(node),
                    revision,
                    paints: materials(node).map(Material::revision).collect(),
                    moving: scene.probe_mover(id),
                })
            });
            visible.order.push((id, pose));
            visible.rows.insert(id, row);
        });
        Some(Arc::new(visible))
    }
}

/// Shared by the live and authored paths. A probe-only source without an
/// owner still follows the world while a camera cell waits for its upload.
#[derive(Clone, Copy)]
pub(in crate::renderer) struct Input<'a> {
    pub scene: &'a Scene,
    pub visible: Option<&'a Visible>,
}
impl<'a> From<&'a Scene> for Input<'a> {
    fn from(scene: &'a Scene) -> Self {
        Self::plain(scene)
    }
}

impl<'a> Input<'a> {
    pub fn identity(self) -> u64 {
        self.scene.stamp().0
    }

    pub fn plain(scene: &'a Scene) -> Self {
        Self { scene, visible: None }
    }

    pub fn visit(self, layers: u32, mut see: impl FnMut(NodeId, &Node, Pose)) {
        let Some(held) = self.visible else { return self.scene.visit(layers, see) };
        for &(id, pose) in &held.order {
            let node = &held.rows[&id].node;
            if node.layers & layers != 0 {
                see(id, node, pose);
            }
        }
        self.scene.visit(layers, |id, node, pose| {
            if node.layers & held.camera == 0 && self.scene.probe_owner(id).is_none() && !held.rows.contains_key(&id) {
                see(id, node, pose);
            }
        });
    }

    fn saved(self, id: NodeId) -> Option<&'a Saved> {
        Some(self.visible?.rows.get(&id)?)
    }

    pub fn get(self, id: NodeId) -> Option<&'a Node> {
        self.saved(id).map(|row| &row.node).or_else(|| self.scene.get(id))
    }

    pub fn revision(self, id: NodeId) -> Option<u64> {
        self.saved(id).map(|row| row.revision).or_else(|| self.scene.revision(id))
    }

    pub fn probe_mover(self, id: NodeId) -> bool {
        self.saved(id).map_or_else(|| self.scene.probe_mover(id), |row| row.moving)
    }
}
