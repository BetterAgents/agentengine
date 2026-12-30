//! The vertices of a glTF file as the streams of a [`Model`].
use super::reader::Reader;
use super::source::{Mesh as SourceMesh, Primitive};
use crate::figure::Morph;
use crate::model::{Lod, Mesh, Model, Surface, octahedral_encode, tangent_encode};
use agentengine_core::{Aabb, Fault, Result, Vec3};

#[derive(Default)]
pub(crate) struct Streams {
    positions: Vec<u8>,
    normals: Vec<u8>,
    /// Filled up with zeros where a surface has none.
    tangents: Vec<u8>,
    has_tangents: bool,
    /// Colour, uv and uv2.
    attributes: Vec<[u8; 20]>,
    has_uv2: bool,
    corners: Vec<u32>,
    wide: bool,
    /// Joints and weights, filled up with zeros where a surface has none.
    influences: Vec<u8>,
    /// The strongest eight of each vertex, kept only if one has more than four.
    influences8: Vec<u8>,
    eight: bool,
    bends: bool,
    /// Of morph targets: position and normal.
    offsets: Vec<[f32; 6]>,
    pub morphs: Vec<Morph>,
    pub keys: Vec<f32>,
}

/// The vertices of one surface, as far as the file has them.
#[derive(Default)]
struct Vertices {
    points: Vec<Vec3>,
    normals: Option<Vec<Vec3>>,
    tangents: Option<Vec<[f32; 4]>>,
    colors: Option<Vec<[u8; 4]>>,
    uvs: Option<Vec<[f32; 2]>>,
    uvs2: Option<Vec<[f32; 2]>>,
    influences: Option<Vec<Influences>>,
    targets: Vec<Vec<[f32; 6]>>,
}

impl Vertices {
    fn read(reader: &Reader, primitive: &Primitive, mesh: &str, bones: &[usize]) -> Result<Option<Self>> {
        let find = |name: &str| primitive.attributes.get(name).copied();
        let Some(position) = find("POSITION") else {
            reader.note(format!("a surface of {mesh} has no positions and is left out"));
            return Ok(None);
        };
        let vectors = |index: usize, count| -> Result<Vec<Vec3>> {
            Ok(reader.numbers::<3>(index, count)?.into_iter().map(Vec3::from).collect())
        };
        let points = vectors(position, None)?;
        let positions = points.len();
        let count = Some(positions);
        let normals = find("NORMAL").map(|i| vectors(i, count)).transpose()?;
        let targets = primitive
            .targets
            .iter()
            .map(|target| {
                let part = |name: &str| target.get(name).map(|i| reader.numbers::<3>(*i, count)).transpose();
                let (points, turns) = (part("POSITION")?, part("NORMAL")?.filter(|_| normals.is_some()));
                let at = |list: &Option<Vec<[f32; 3]>>, i: usize| list.as_ref().map_or([0.0; 3], |list| list[i]);
                let row = |i| {
                    let ([x, y, z], [a, b, c]) = (at(&points, i), at(&turns, i));
                    [x, y, z, a, b, c]
                };
                Ok((0..positions).map(row).collect())
            })
            .collect::<Result<_>>()?;
        for name in primitive.attributes.keys() {
            let known = ["POSITION", "NORMAL", "TANGENT", "COLOR_0", "TEXCOORD_0", "TEXCOORD_1"].contains(&&**name);
            if !(known || name.starts_with('_') || name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_")) {
                reader.note(format!("{mesh} has {name}, which is not read"));
            }
        }
        Ok(Some(Self {
            // Without normals, tangents mean nothing.
            tangents: find("TANGENT")
                .filter(|_| normals.is_some())
                .map(|i| reader.numbers::<4>(i, count))
                .transpose()?,
            normals,
            colors: find("COLOR_0").map(|i| reader.colors(i, points.len())).transpose()?,
            uvs: find("TEXCOORD_0").map(|i| reader.numbers::<2>(i, count)).transpose()?,
            uvs2: find("TEXCOORD_1").map(|i| reader.numbers::<2>(i, count)).transpose()?,
            influences: influences(reader, primitive, points.len(), mesh, bones)?,
            targets,
            points,
        }))
    }

    /// Give each corner a vertex of its own, with the normal of its face.
    fn flatten(&mut self, corners: &mut Vec<u32>) {
        fn pick<T: Copy>(list: &mut Vec<T>, corners: &[u32]) {
            *list = corners.iter().map(|c| list[*c as usize]).collect();
        }
        pick(&mut self.points, corners);
        self.colors.iter_mut().for_each(|list| pick(list, corners));
        self.uvs.iter_mut().for_each(|list| pick(list, corners));
        self.uvs2.iter_mut().for_each(|list| pick(list, corners));
        self.influences.iter_mut().for_each(|list| pick(list, corners));
        self.targets.iter_mut().for_each(|list| pick(list, corners));
        let normal = |[a, b, c]: &[Vec3; 3]| {
            // Clockwise by now.
            let n = (*c - *a).cross(*b - *a);
            let length = (n.x * n.x + n.y * n.y + n.z * n.z).sqrt();
            if length > 0.0 { Vec3::new(n.x / length, n.y / length, n.z / length) } else { Vec3::new(0.0, 1.0, 0.0) }
        };
        self.normals = Some(self.points.as_chunks::<3>().0.iter().flat_map(|face| [normal(face); 3]).collect());
        *corners = (0..corners.len() as u32).collect();
    }
}

type Strongest<const N: usize> = ([u16; N], [f32; N]);

/// The four strongest joints of a vertex, the eight strongest, and whether it has more than four.
type Influences = (Strongest<4>, Strongest<8>, bool);

/// The first joints of a list, with weights that add up to one. Nothing if they have no weight.
fn strongest<const N: usize>(list: &[(u32, f32)]) -> Option<Strongest<N>> {
    let kept: f32 = list.iter().take(N).map(|(_, weight)| weight).sum();
    let (mut joints, mut weights) = ([0; N], [0.0; N]);
    for (i, (joint, weight)) in list.iter().take(N).enumerate() {
        joints[i] = u16::try_from(*joint).unwrap_or(u16::MAX);
        weights[i] = weight / kept;
    }
    (kept > 0.0 && kept.is_finite()).then_some((joints, weights))
}

/// The strongest four and the strongest eight of the joints of one vertex.
fn ranked(list: &mut [(u32, f32)], bones: &[usize]) -> (Option<Strongest<4>>, Option<Strongest<8>>) {
    // The first of equal ones stays first.
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    let four = strongest(list);
    // Two copies of a vertex can name equal joints in another order. Both must drop the same ones.
    if list.windows(2).any(|two| two[0].1 == two[1].1) {
        let bone = |joint: u32| (bones.get(joint as usize), joint);
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| bone(a.0).cmp(&bone(b.0))));
    }
    (four, strongest(list))
}

/// The strongest joints of each vertex. `bones` has the node of each joint.
fn influences(
    reader: &Reader,
    primitive: &Primitive,
    count: usize,
    mesh: &str,
    bones: &[usize],
) -> Result<Option<Vec<Influences>>> {
    let mut all: Vec<Vec<(u32, f32)>> = Vec::new();
    for set in 0.. {
        let part = |name: &str| primitive.attributes.get(&format!("{name}_{set}")).copied();
        let (Some(joints), Some(weights)) = (part("JOINTS"), part("WEIGHTS")) else { break };
        let joints = reader.integers::<4>(joints, Some(count))?;
        let weights = reader.numbers::<4>(weights, Some(count))?;
        all.resize(count, Vec::new());
        for ((list, joints), weights) in all.iter_mut().zip(joints).zip(weights) {
            list.extend(joints.into_iter().zip(weights).filter(|(_, weight)| *weight > 0.0));
        }
    }
    if all.is_empty() {
        return Ok(None);
    }
    let (mut many, mut dropped, mut uneven, mut loose) = (0, 0, 0, 0);
    let reduce = |mut list: Vec<(u32, f32)>| {
        let whole: f32 = list.iter().map(|(_, weight)| weight).sum();
        many += usize::from(list.len() > 4);
        dropped += usize::from(list.len() > 8);
        uneven += usize::from(!list.is_empty() && (whole - 1.0).abs() > 0.02);
        let (four, eight) = ranked(&mut list, bones);
        loose += usize::from(four.is_none());
        let first = |i| f32::from(i == 0);
        (
            four.unwrap_or(([0; 4], std::array::from_fn(first))),
            eight.unwrap_or(([0; 8], std::array::from_fn(first))),
            list.len() > 4,
        )
    };
    let rows = all.into_iter().map(reduce).collect();
    if many > 0 {
        let kept = "the strongest 4 are kept, or 8 if its figure has `joints = 8`";
        reader.note(format!("{many} vertices of {mesh} hang on more than 4 joints, {kept}"));
    }
    if dropped > 0 {
        reader.note(format!(
            "{dropped} vertices of {mesh} hang on more than 8 joints, of which 8 are the most a figure can use"
        ));
    }
    if uneven > 0 {
        reader.note(format!("the weights of {uneven} vertices of {mesh} did not add up to 1 and were scaled"));
    }
    if loose > 0 {
        reader.note(format!("{loose} vertices of {mesh} hang on no joint and follow the first one"));
    }
    Ok(Some(rows))
}

impl Streams {
    pub(super) fn add_mesh(&mut self, reader: &Reader, index: usize, mesh: &SourceMesh) -> Result<Mesh> {
        let mut surfaces = Vec::with_capacity(mesh.primitives.len());
        let mut first = Vec::new();
        let document = reader.document;
        let skin = document.nodes.iter().find(|node| node.mesh == Some(index as u32)).and_then(|node| node.skin);
        let bones = skin.and_then(|skin| document.skins.get(skin)).map_or(&[][..], |skin| &skin.joints);
        let targets = mesh.primitives.iter().map(|p| p.targets.len()).max().unwrap_or(0);
        for primitive in &mesh.primitives {
            let start = self.offsets.len() as u32;
            if let Some(surface) = self.add_surface(reader, primitive, &mesh.name, bones)? {
                // Every surface has as many targets as the mesh, some of them empty.
                self.offsets.resize(start as usize + targets * surface.vertices as usize, [0.0; 6]);
                first.push(start);
                surfaces.push(surface);
            }
        }
        if targets > 0 {
            let name = |i| mesh.extras.target_names.get(i).cloned().unwrap_or_else(|| format!("target{i}"));
            let mut weights = mesh.weights.clone().unwrap_or_default();
            weights.resize(targets, 0.0);
            self.morphs.push(Morph { mesh: index as u32, names: (0..targets).map(name).collect(), weights, first });
        }
        let bounds = surfaces.iter().map(|s| s.bounds).reduce(merge).unwrap_or_default();
        Ok(Mesh { name: mesh.name.clone(), bounds, surfaces })
    }

    fn add_surface(
        &mut self,
        reader: &Reader,
        primitive: &Primitive,
        mesh: &str,
        bones: &[usize],
    ) -> Result<Option<Surface>> {
        let mode = primitive.mode.unwrap_or(4);
        if !(4..=6).contains(&mode) {
            reader.note(format!("{mesh} has points or lines, which are left out"));
            return Ok(None);
        }
        for name in ["KHR_draco_mesh_compression", "EXT_meshopt_compression"] {
            if primitive.extensions.contains_key(name) {
                return Err(compressed(name));
            }
        }
        let Some(mut from) = Vertices::read(reader, primitive, mesh, bones)? else { return Ok(None) };
        let mut lods = &primitive.extras.lods[..];
        let mut corners = reader.corners(primitive.indices, mode, from.points.len() as u32)?;
        if from.normals.is_none() {
            from.flatten(&mut corners);
            if !lods.is_empty() {
                reader.note(format!("{mesh} has levels of detail but no normals, so the levels are left out"));
                lods = &[];
            }
        }
        let mut surface = self.push_surface(from, primitive.material, corners)?;
        surface.lods = lods
            .iter()
            .map(|lod| {
                let corners = reader.corners(Some(lod.indices), 4, surface.vertices)?;
                let (first_index, indices) = self.push_corners(corners);
                Ok(Lod { edge: lod.edge, first_index, indices })
            })
            .collect::<Result<_>>()?;
        Ok(Some(surface))
    }

    /// Geometry made in code uses the same streams as a file.
    pub(crate) fn rigid(
        &mut self,
        material: u32,
        points: Vec<Vec3>,
        normals: Vec<Vec3>,
        colors: Vec<[u8; 4]>,
        uvs: Vec<[f32; 2]>,
        corners: Vec<u32>,
    ) -> Result<Surface> {
        let from =
            Vertices { points, normals: Some(normals), colors: Some(colors), uvs: Some(uvs), ..Vertices::default() };
        self.push_surface(from, Some(material), corners)
    }

    fn push_surface(&mut self, from: Vertices, material: Option<u32>, corners: Vec<u32>) -> Result<Surface> {
        let bounds =
            bounds(&from.points).ok_or_else(|| Fault::new("a surface without points, or with infinite ones"))?;
        let vertices = from.points.len() as u32;
        let first_vertex = self.attributes.len() as u32;
        self.push_vertices(from);
        self.wide |= vertices > 1 << 16;
        let (first_index, indices) = self.push_corners(corners);
        Ok(Surface { material, bounds, first_vertex, vertices, first_index, indices, lods: Vec::new() })
    }

    fn push_vertices(&mut self, from: Vertices) {
        let count = from.points.len();
        self.positions.extend(from.points.iter().flat_map(|p| [p.x, p.y, p.z]).flat_map(f32::to_le_bytes));
        let push = |stream: &mut Vec<u8>, code: [u16; 2]| stream.extend(code.iter().flat_map(|n| n.to_le_bytes()));
        for normal in from.normals.iter().flatten() {
            push(&mut self.normals, octahedral_encode(*normal));
        }
        match &from.tangents {
            Some(list) => list.iter().for_each(|t| push(&mut self.tangents, tangent_encode(*t))),
            None => self.tangents.resize(self.tangents.len() + 4 * count, 0),
        }
        self.has_tangents |= from.tangents.is_some();
        self.has_uv2 |= from.uvs2.is_some();
        let pair = |list: &Option<Vec<[f32; 2]>>, i: usize| {
            let [u, v] = list.as_ref().map_or([0.0; 2], |list| list[i]).map(f32::to_le_bytes);
            [u[0], u[1], u[2], u[3], v[0], v[1], v[2], v[3]]
        };
        for i in 0..count {
            let mut row = [0; 20];
            row[..4].copy_from_slice(&from.colors.as_ref().map_or([255; 4], |list| list[i]));
            row[4..12].copy_from_slice(&pair(&from.uvs, i));
            row[12..].copy_from_slice(&pair(&from.uvs2, i));
            self.attributes.push(row);
        }
        match &from.influences {
            Some(list) => {
                for (four, eight, _) in list {
                    self.influences.extend_from_slice(influence_code(four).as_flattened().as_flattened());
                    self.influences8.extend_from_slice(influence_code(eight).as_flattened().as_flattened());
                }
                self.eight |= list.iter().any(|(.., more)| *more);
            }
            None => {
                self.influences.resize(self.influences.len() + 16 * count, 0);
                self.influences8.resize(self.influences8.len() + 32 * count, 0);
            }
        }
        self.bends |= from.influences.is_some();
        self.offsets.extend(from.targets.into_iter().flatten());
    }

    fn push_corners(&mut self, corners: Vec<u32>) -> (u32, u32) {
        let first = self.corners.len() as u32;
        self.corners.extend(&corners);
        (first, corners.len() as u32)
    }

    pub fn finish(self, mut model: Model) -> Result<Model> {
        model.vertices = self.attributes.len() as u32;
        model.indices = self.corners.len() as u32;
        (model.wide, model.tangents, model.uv2) = (self.wide, self.has_tangents, self.has_uv2);
        (model.bends, model.offsets, model.keys) = (self.bends, self.offsets.len() as u32, self.keys.len() as u32);
        model.eight_joints = self.eight;
        model.morphs = self.morphs;
        let mut data = self.positions;
        data.extend(self.normals);
        if self.has_tangents {
            data.extend(self.tangents);
        }
        let stride = model.attribute_stride();
        data.extend(self.attributes.iter().flat_map(|row| &row[..stride]));
        if self.wide {
            data.extend(self.corners.iter().flat_map(|c| c.to_le_bytes()));
        } else {
            data.extend(self.corners.iter().flat_map(|c| (*c as u16).to_le_bytes()));
        }
        if self.bends {
            data.extend(self.influences);
        }
        if self.eight {
            data.extend(self.influences8);
        }
        data.extend(self.offsets.as_flattened().iter().flat_map(|n| n.to_le_bytes()));
        data.extend(self.keys.iter().flat_map(|n| n.to_le_bytes()));
        model.data = data;
        model.checked()
    }
}

pub(super) fn compressed(name: &str) -> Fault {
    Fault::new(format!("its vertices are compressed with {name}, which is not read"))
        .fix("export it without compression")
}

/// The weights add up to exactly one after rounding too, or a figure would shrink a little.
fn influence_code<const N: usize>((joints, weights): &Strongest<N>) -> [[[u8; 2]; N]; 2] {
    let mut code = weights.map(|w| (w * 65535.0).round() as u16);
    // The first is the strongest.
    code[0] = 65535 - code[1..].iter().fold(0u16, |sum, w| sum.saturating_add(*w));
    [*joints, code].map(|row| row.map(u16::to_le_bytes))
}

/// The size of a flat surface across it, as in Godot, so that its box is never
/// empty.
const THINNEST: f32 = 1e-5;

fn bounds(points: &[Vec3]) -> Option<Aabb> {
    let (mut low, mut high) = (*points.first()?, *points.first()?);
    for p in points {
        if !p.is_finite() {
            return None;
        }
        low = Vec3::new(low.x.min(p.x), low.y.min(p.y), low.z.min(p.z));
        high = Vec3::new(high.x.max(p.x), high.y.max(p.y), high.z.max(p.z));
    }
    let size = high - low;
    Some(Aabb { position: low, size: Vec3::new(size.x.max(THINNEST), size.y.max(THINNEST), size.z.max(THINNEST)) })
}

fn merge(a: Aabb, b: Aabb) -> Aabb {
    let (a_end, b_end) = (a.position + a.size, b.position + b.size);
    let low = Vec3::new(a.position.x.min(b.position.x), a.position.y.min(b.position.y), a.position.z.min(b.position.z));
    let high = Vec3::new(a_end.x.max(b_end.x), a_end.y.max(b_end.y), a_end.z.max(b_end.z));
    Aabb { position: low, size: high - low }
}

#[test]
fn skin_reads_the_original_four_joint_blob_with_offsets_and_keys() -> Result<()> {
    use crate::Asset;
    // The original header says nothing about eight joints. Each stream follows the one before, up to the last key.
    let header = serde_json::json!({
        "nodes":[], "meshes":[], "materials":[], "vertices":2, "indices":0,
        "wide":false, "tangents":false, "uv2":false, "bends":true, "offsets":1, "keys":1
    });
    let mut data = vec![0; 2 * (12 + 4 + 12)];
    let joints = [0, 1, 0, 0, 32767, 32768, 0, 0, 1, 0, 0, 0, 65535, 0, 0, 0]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let offset = [1., 2., 3., 0., 0., 0.].into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    data.extend(&joints);
    data.extend(&offset);
    data.extend(0.75f32.to_le_bytes());
    let model = Model::decode("pair.gltf", &crate::blob::pack(&header, data)?)?;
    assert_eq!(model.influence_data(), joints);
    assert!(model.influence8_data().is_empty());
    assert_eq!(model.offset_data(), offset);
    assert_eq!(model.keys(), [0.75]);
    assert_eq!(serde_json::to_value(&model).unwrap(), header);
    Ok(())
}

#[test]
fn skin_drops_the_same_bone_of_a_tie_whatever_the_file_calls_it() -> Result<()> {
    use crate::{Asset, read_gltf};
    use serde_json::json;
    // Two meshes meet at a seam. Their skins number the last two bones the other way around.
    let mut accessors = Vec::new();
    let mut data: Vec<u8> = Vec::new();
    for (mesh, [a, b]) in [[7, 8], [8, 7]].into_iter().enumerate() {
        let at = 108 * mesh;
        accessors.push(json!({"bufferView":0,"componentType":5126,"type":"VEC3","byteOffset":at,"count":3}));
        for part in 0..6 {
            accessors.push(json!({"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":at + 12 + 4 * part,
                "count":3,"normalized":part % 2 == 1}));
        }
        // The first two name the bones that tie for the eighth place in another order. All nine of the last tie.
        for (point, row) in [
            (Vec3::ZERO, [0, 1, 2, 3, 31, 31, 31, 31, 4, 5, 6, a, 31, 31, 31, 19, b, 0, 0, 0, 19, 0, 0, 0]),
            (Vec3::RIGHT, [0, 1, 2, 3, 31, 31, 31, 31, 4, 5, 6, b, 31, 31, 31, 19, a, 0, 0, 0, 19, 0, 0, 0]),
            (Vec3::UP, [b, a, 6, 5, 28, 28, 28, 28, 4, 3, 2, 1, 28, 28, 28, 28, 0, 0, 0, 0, 28, 0, 0, 0]),
        ] {
            data.extend(point.to_array().into_iter().flat_map(f32::to_le_bytes));
            data.extend(row);
        }
    }
    let mesh = |i: usize| {
        json!({"primitives":[{"attributes":{"POSITION":i,"JOINTS_0":i + 1,"WEIGHTS_0":i + 2,
        "JOINTS_1":i + 3,"WEIGHTS_1":i + 4,"JOINTS_2":i + 5,"WEIGHTS_2":i + 6}}]})
    };
    let text = json!({
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{},{},{},{},{},{"mesh":1,"skin":1}],
        "skins":[{"joints":[1,2,3,4,5,6,7,8,9]},{"joints":[1,2,3,4,5,6,7,9,8]}],
        "meshes":[mesh(0), mesh(7)],
        "buffers":[{"uri":"points.bin","byteLength":data.len()}],
        "bufferViews":[{"buffer":0,"byteLength":data.len(),"byteStride":36}],
        "accessors":accessors
    });
    let read = |data: &[u8]| read_gltf("ties.gltf", text.to_string().as_bytes(), |_| Some(data.to_vec()));
    let model = read(&data)?.model;
    let model = Model::decode("", &model.encode()?)?;
    let rows = |model: &Model, mesh: usize| model.influences8(&model.meshes[mesh].surfaces[0]);
    for (mesh, last) in [(0, 7), (1, 8)] {
        for (joints, weights) in rows(&model, mesh) {
            assert_eq!(joints, [0, 1, 2, 3, 4, 5, 6, last]);
            assert!(weights.iter().all(|w| (w - 1. / 8.).abs() < 0.05));
        }
    }
    // Flattening the face reverses the last two corners. The four of a linear skin keep the order of the file.
    assert_eq!(model.influences(&model.meshes[0].surfaces[0])[1].0, [8, 7, 6, 5]);
    // A weaker ninth never displaces the eighth, even if its bone comes first.
    for row in data.chunks_exact_mut(36) {
        row[16..20].copy_from_slice(&[40, 37, 34, 32]);
        row[24..28].copy_from_slice(&[30, 27, 23, 19]);
        row[32] = 18;
    }
    let last = |mesh| rows(&read(&data).unwrap().model, mesh).iter().map(|(j, _)| j[7]).collect::<Vec<_>>();
    assert_eq!([last(0), last(1)], [[7, 1, 8], [8, 1, 7]]);
    Ok(())
}

#[test]
fn skin_keeps_eight_weights_through_flattening_and_cooking() -> Result<()> {
    use crate::{Asset, read_gltf};

    // No normals: the loader gives each corner its own vertex. The strongest joint
    // is in the second quartet, and two equal weights straddle the fourth place.
    let source = r#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{},{},{},{}],
        "skins":[{"joints":[1,2,3,4,5,6,7,8]}],
        "meshes":[{"name":"triangle","primitives":[
            {"attributes":{"POSITION":0}},
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}},
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}},
            {"attributes":{"POSITION":0}}]}],
        "buffers":[{"uri":"data.bin","byteLength":84}],
        "bufferViews":[{"buffer":0,"byteLength":84,"byteStride":28}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":3,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":3,"normalized":true}]
    }"#;
    let mut data = Vec::new();
    for point in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
        data.extend(point.into_iter().flat_map(f32::to_le_bytes));
        data.extend([0, 1, 2, 3, 50, 40, 20, 10, 4, 5, 6, 7, 100, 20, 9, 6]);
    }
    let read = |text: &str, bytes: &[u8]| read_gltf("triangle.gltf", text.as_bytes(), |_| Some(bytes.to_vec()));
    let model = read(source, &data)?.model;
    let [before, surface, ordinary, after] = model.meshes[0].surfaces.as_slice() else { panic!("four surfaces") };
    for other in [before, after] {
        assert_eq!(model.influences8(other), vec![([0; 8], [0.; 8]); 3]);
    }
    let four = model.influences(surface);
    let eight = model.influences8(surface);
    let plain = read(&source.replace(",\"JOINTS_1\":3,\"WEIGHTS_1\":4", ""), &data)?.model;
    assert!(plain.influences8(surface).is_empty());
    assert!(serde_json::to_value(&plain).unwrap().get("eight_joints").is_none());
    assert!(plain.influence8_data().is_empty());
    assert_eq!(plain.influence_data().len(), 12 * 16);
    assert_eq!(model.influence_data().len(), 12 * 16);
    assert_eq!(model.influence8_data().len(), 12 * 32);
    assert_eq!(model.influences(ordinary), plain.influences(ordinary));
    let range = ordinary.first_vertex as usize * 16..after.first_vertex as usize * 16;
    assert_eq!(model.influence_data()[range.clone()], plain.influence_data()[range]);
    for (j, w) in four {
        assert_eq!(j, [4, 0, 1, 2]);
        for (got, expected) in w.into_iter().zip([100., 50., 40., 20.]) {
            assert!((got - expected / 210.).abs() < 3e-5);
        }
    }
    for (j, w) in eight {
        assert_eq!(j, [4, 0, 1, 2, 5, 3, 6, 7]);
        for (got, expected) in w.into_iter().zip([100., 50., 40., 20., 20., 10., 9., 6.]) {
            assert!((got - expected / 255.).abs() < 3e-5);
        }
        assert!((w.iter().sum::<f32>() - 1.).abs() < 1e-6);
    }
    assert_eq!(Model::decode("", &model.clone().encode()?)?, model);
    let mut broken = model.clone();
    let start = broken.data.len() - broken.influence8_data().len();
    broken.data[start + 32 * surface.first_vertex as usize] = 8;
    assert!(broken.checked().unwrap_err().cause.contains("does not have"));
    let twelve = source.replace("\"WEIGHTS_1\":4", "\"WEIGHTS_1\":4,\"JOINTS_2\":3,\"WEIGHTS_2\":4");
    let twelve = read(&twelve, &data)?.model;
    assert!(twelve.notes.iter().any(|s| s.contains("more than 8")));
    assert_eq!(twelve.influences8(surface)[0].0, [4, 4, 0, 1, 2, 5, 5, 3]);
    data[23] = 8;
    let fault = read(source, &data).unwrap_err();
    assert!(fault.cause.contains("joint") && !fault.fix.is_empty());
    Ok(())
}

#[test]
fn joints_are_ranked_and_packed_as_with_two_sorts() {
    let bones = [5, 3, 9, 1, 8, 2, 7, 4, 6, 0];
    let ranked_twice = |list: &mut [(u32, f32)]| {
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
        let four: Option<Strongest<4>> = strongest(list);
        let bone = |joint: u32| (bones.get(joint as usize), joint);
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| bone(a.0).cmp(&bone(b.0))));
        (four, strongest::<8>(list))
    };
    let packed = |joints: &[u16], weights: &[f32]| -> Vec<u8> {
        let mut code: Vec<u16> = weights.iter().map(|w| (w * 65535.0).round() as u16).collect();
        code[0] = 65535 - code[1..].iter().fold(0u16, |sum, w| sum.saturating_add(*w));
        joints.iter().chain(&code).flat_map(|n| n.to_le_bytes()).collect()
    };
    // No weight, one joint, four, five and nine, with and without ties. Joint 12 has no bone.
    let weights: [&[f32]; 11] = [
        &[],
        &[0.7],
        &[0.4, 0.3, 0.2, 0.1],
        &[0.25; 4],
        &[0.1, 0.4, 0.4, 0.1],
        &[f32::INFINITY, 0.5, f32::INFINITY],
        &[0.3, 0.1, 0.2, 0.15, 0.25],
        &[0.1, 0.3, 0.1, 0.2, 0.3],
        &[0.05, 0.2, 0.1, 0.15, 0.12, 0.08, 0.14, 0.09, 0.07],
        &[0.1, 0.2, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1],
        &[1.0 / 9.0; 9],
    ];
    for weights in weights {
        for joints in [[0, 1, 2, 3, 4, 5, 6, 7, 8], [8, 12, 6, 5, 4, 3, 2, 1, 0], [3, 3, 9, 9, 12, 1, 0, 7, 5]] {
            let list: Vec<(u32, f32)> = joints.into_iter().zip(weights.iter().copied()).collect();
            let (mut new, mut old) = (list.clone(), list);
            let (four, eight) = ranked(&mut new, &bones);
            assert_eq!((four, eight), ranked_twice(&mut old), "{old:?}");
            assert_eq!(new, old);
            if let Some(row) = four {
                assert_eq!(influence_code(&row).as_flattened().as_flattened(), packed(&row.0, &row.1));
            }
            if let Some(row) = eight {
                assert_eq!(influence_code(&row).as_flattened().as_flattened(), packed(&row.0, &row.1));
            }
        }
    }
}
