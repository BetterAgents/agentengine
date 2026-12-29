//! What a face adds to a file.
use crate::glb::broken;
pub use crate::glb::{File, list};
use crate::head::{Space, Vertex};
use agentengine_assets::Model;
use agentengine_core::{Fault, Result, Vec3};
use serde_json::{Value, json};

impl File {
    /// Clips lay weights out by mesh, while drawing consumes them in node order.
    /// Move just the meshes with targets and update all their references. Keep
    /// the node numbers used by the animation channels and skins unchanged.
    pub fn order_morphs(&mut self, model: &Model, card_node: Option<usize>) -> Result<()> {
        let meshes = list(&mut self.root, "meshes")?;
        let has_targets = |mesh: &Value| {
            mesh["primitives"].as_array().is_some_and(|primitives| {
                primitives.iter().any(|p| p["targets"].as_array().is_some_and(|v| !v.is_empty()))
            })
        };
        let slots: Vec<_> = (0..meshes.len()).filter(|&i| has_targets(&meshes[i])).collect();
        let mut nodes: Vec<_> = model.nodes.iter().map(|n| n.mesh.map(|m| m as usize)).collect();
        if let Some(i) = card_node {
            nodes.insert(i, Some(model.meshes.len()));
        }
        let order: Vec<_> = nodes.into_iter().flatten().filter(|i| slots.binary_search(i).is_ok()).collect();
        if slots == order {
            return Ok(());
        }
        let mut used = order.clone();
        used.sort_unstable();
        if used != slots {
            return Err(Fault::new("each mesh with morph targets needs one node")
                .fix("remove unused shapes and make instanced meshes with shapes unique before export"));
        }
        let mut remap: Vec<_> = (0..meshes.len()).collect();
        let mut sorted: Vec<_> = order.iter().map(|&i| meshes[i].take()).collect();
        for ((from, to), mesh) in order.into_iter().zip(slots).zip(sorted.drain(..)) {
            remap[from] = to;
            meshes[to] = mesh;
        }
        for node in list(&mut self.root, "nodes")? {
            if let Some(mesh) = node["mesh"].as_u64() {
                node["mesh"] = (*remap.get(mesh as usize).ok_or_else(broken)?).into();
            }
        }
        Ok(())
    }

    fn column(&mut self, bytes: impl IntoIterator<Item = u8>, count: usize, kind: u32, shape: &str) -> usize {
        let view = self.view(bytes);
        self.accessors.push(json!({"bufferView":view,"count":count,"componentType":kind,"type":shape}));
        self.accessors.len() - 1
    }

    pub fn indices(&mut self, triangles: &[[u32; 3]]) -> usize {
        let corners = triangles.as_flattened();
        if corners.iter().all(|i| *i < 65535) {
            self.column(corners.iter().flat_map(|&i| (i as u16).to_le_bytes()), corners.len(), 5123, "SCALAR")
        } else {
            self.column(corners.iter().flat_map(|i| i.to_le_bytes()), corners.len(), 5125, "SCALAR")
        }
    }

    pub fn targets(&mut self, vertices: &[Vertex], space: &Space, offsets: &[Vec<Vec3>]) -> Result<Value> {
        let mut targets = Vec::new();
        let bases: Vec<_> = vertices.iter().map(|v| space.at(v).basis.inverse()).collect();
        for shape in offsets {
            let delta: Vec<_> = bases.iter().zip(shape).map(|(b, d)| *b * *d).collect();
            if delta.len() != vertices.len() || delta.iter().any(|v| !v.is_finite()) {
                return Err(
                    Fault::new("a face shape has invalid offsets").fix("check the scale of the head and the width")
                );
            }
            targets.push(json!({"POSITION":self.vectors(&delta,true)}));
        }
        Ok(targets.into())
    }

    pub fn surface(
        &mut self,
        space: &Space,
        material: Option<usize>,
        vertices: &[Vertex],
        triangles: &[[u32; 3]],
        offsets: &[Vec<Vec3>],
    ) -> Result<Value> {
        let count = vertices.len();
        if count == 0 || triangles.is_empty() {
            return Err(Fault::new("empty face surface").fix("export a mesh with triangles"));
        }
        let mut points = Vec::with_capacity(count);
        let mut normals = Vec::with_capacity(count);
        for v in vertices {
            let place = space.at(v);
            let p = place.affine_inverse() * v.p;
            let n = (place.basis.transposed() * v.n).normalized();
            if place.basis.determinant() == 0. || !p.is_finite() || !n.is_finite() {
                return Err(
                    Fault::new("the face cannot follow a flat transform").fix("give the mesh and bones nonzero scales")
                );
            }
            points.push(p);
            normals.push(n);
        }
        let position = self.vectors(&points, false);
        let normal =
            self.column(normals.iter().flat_map(|n| n.to_array()).flat_map(f32::to_le_bytes), count, 5126, "VEC3");
        let mut attributes = json!({"POSITION":position,"NORMAL":normal});
        if vertices.iter().any(|v| v.uv != agentengine_core::Vec2::ZERO) {
            attributes["TEXCOORD_0"] = self
                .column(vertices.iter().flat_map(|v| v.uv.to_array()).flat_map(f32::to_le_bytes), count, 5126, "VEC2")
                .into();
        }
        if vertices.iter().any(|v| v.color != agentengine_core::Vec4::ONE) {
            let colors = vertices.iter().flat_map(|v| v.color.to_array()).map(|n| (n * 255.).round() as u8);
            let i = self.column(colors, count, 5121, "VEC4");
            self.accessors[i]["normalized"] = true.into();
            attributes["COLOR_0"] = i.into();
        }
        if !space.bones.is_empty() {
            let joints = vertices.iter().flat_map(|v| v.joints).flat_map(|(j, _)| j.to_le_bytes());
            let weights = vertices.iter().flat_map(|v| v.joints).flat_map(|(_, w)| w.to_le_bytes());
            attributes["JOINTS_0"] = self.column(joints, count, 5123, "VEC4").into();
            attributes["WEIGHTS_0"] = self.column(weights, count, 5126, "VEC4").into();
        }
        let mut surface = json!({"attributes":attributes,"indices":self.indices(triangles),"targets":self.targets(vertices,space,offsets)?});
        if let Some(i) = material {
            surface["material"] = i.into();
        }
        Ok(surface)
    }

    pub fn mouth_material(&mut self) -> Result<usize> {
        let materials = list(&mut self.root, "materials")?;
        materials.push(json!({"name":"Mouth","pbrMetallicRoughness":{"metallicFactor":0,"roughnessFactor":1}}));
        Ok(materials.len() - 1)
    }
}
