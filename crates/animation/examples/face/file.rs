//! Append to a self-contained GLB. The old views, in particular the images, binds and
//! animation keys, keep their bytes and their indices.
use crate::head::{Space, Vertex};
use agentengine_assets::Model;
use agentengine_core::{Fault, Result, Vec3};
use serde_json::{Value, json};

pub struct File {
    pub root: Value,
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

fn broken() -> Fault {
    Fault::new("expected a GLB with one embedded buffer").fix("export a binary glTF 2.0 file with its pictures inside")
}

pub fn list<'a>(object: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    let map = object.as_object_mut().ok_or_else(broken)?;
    map.entry(key).or_insert_with(|| json!([])).as_array_mut().ok_or_else(broken)
}

impl File {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let number = |i: usize| bytes.get(i..)?.first_chunk::<4>().copied().map(u32::from_le_bytes).map(|n| n as usize);
        let end = 20 + number(12).ok_or_else(broken)?;
        if !bytes.starts_with(b"glTF")
            || number(4) != Some(2)
            || number(8) != Some(bytes.len())
            || bytes.get(16..20) != Some(b"JSON")
            || bytes.get(end + 4..end + 8) != Some(b"BIN\0")
            || number(end) != Some(bytes.len().saturating_sub(end + 8))
        {
            return Err(broken());
        }
        let mut root: Value = serde_json::from_slice(&bytes[20..end])
            .map_err(|e| Fault::new(e.to_string()).fix("export the GLB again"))?;
        if list(&mut root, "buffers")?.len() != 1
            || !root["buffers"][0].is_object()
            || !root["buffers"][0]["uri"].is_null()
            || root["images"].as_array().is_some_and(|images| {
                images.iter().any(|image| image["uri"].as_str().is_some_and(|s| !s.starts_with("data:")))
            })
        {
            return Err(broken());
        }
        let views = std::mem::take(list(&mut root, "bufferViews")?);
        let accessors = std::mem::take(list(&mut root, "accessors")?);
        Ok(Self { root, data: bytes[end + 8..].to_vec(), views, accessors })
    }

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

    pub fn finish(mut self) -> Result<Vec<u8>> {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        self.root["buffers"][0]["byteLength"] = self.data.len().into();
        self.root["bufferViews"] = self.views.into();
        self.root["accessors"] = self.accessors.into();
        let mut text = self.root.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let size = u32::try_from(28 + text.len() + self.data.len())
            .map_err(|_| Fault::new("the new GLB is over 4 GiB").fix("reduce the model with tidy first"))?;
        let head = [2u32, size, text.len() as u32].map(u32::to_le_bytes);
        Ok([
            b"glTF",
            head.as_flattened(),
            b"JSON",
            &text,
            &(self.data.len() as u32).to_le_bytes(),
            b"BIN\0",
            &self.data,
        ]
        .concat())
    }

    fn view(&mut self, bytes: impl IntoIterator<Item = u8>) -> usize {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let start = self.data.len();
        self.data.extend(bytes);
        self.views.push(json!({"buffer":0,"byteOffset":start,"byteLength":self.data.len()-start}));
        self.views.len() - 1
    }

    fn column(&mut self, bytes: impl IntoIterator<Item = u8>, count: usize, kind: u32, shape: &str) -> usize {
        let view = self.view(bytes);
        self.accessors.push(json!({"bufferView":view,"count":count,"componentType":kind,"type":shape}));
        self.accessors.len() - 1
    }

    /// Most vertices do not move at all. A sparse glTF accessor leaves them out of the file.
    fn vectors(&mut self, points: &[Vec3], delta: bool) -> usize {
        let mut low = Vec3::INF;
        let mut high = -low;
        let mut moved = Vec::new();
        for (i, p) in points.iter().enumerate() {
            low = low.min(*p);
            high = high.max(*p);
            if delta && *p != Vec3::ZERO {
                moved.push(i as u32);
            }
        }
        let mut accessor =
            json!({"count":points.len(),"componentType":5126,"type":"VEC3","min":low.to_array(),"max":high.to_array()});
        if delta && moved.len() * 2 < points.len() {
            if !moved.is_empty() {
                let indices = self.view(moved.iter().flat_map(|i| i.to_le_bytes()));
                let values =
                    self.view(moved.iter().flat_map(|&i| points[i as usize].to_array()).flat_map(f32::to_le_bytes));
                accessor["sparse"] = json!({"count":moved.len(),"indices":{"bufferView":indices,"componentType":5125},"values":{"bufferView":values}});
            }
        } else {
            accessor["bufferView"] =
                self.view(points.iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes)).into();
        }
        self.accessors.push(accessor);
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
