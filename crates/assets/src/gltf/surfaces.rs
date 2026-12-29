//! The vertices of a glTF file as the streams of a [`Model`].
use super::reader::Reader;
use super::source::{Mesh as SourceMesh, Primitive};
use crate::figure::{JointTie, JointTies, MAX_INFLUENCES, Morph};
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
    more: Vec<u8>,
    ties: JointTies,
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
    influences: Option<Influences>,
    targets: Vec<Vec<[f32; 6]>>,
}

impl Vertices {
    fn read(reader: &Reader, primitive: &Primitive, mesh: &str) -> Result<Option<Self>> {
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
            influences: influences(reader, primitive, points.len(), mesh)?,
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
        if let Some(influences) = &mut self.influences {
            pick(&mut influences.first, corners);
            if !influences.more.is_empty() {
                pick(&mut influences.more, corners);
            }
            if !influences.ties.is_empty() {
                let ties = std::mem::take(&mut influences.ties);
                for (i, corner) in corners.iter().enumerate() {
                    if let Some(tie) = ties.get(corner) {
                        influences.ties.insert(i as u32, tie.clone());
                    }
                }
            }
        }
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

struct Influences {
    first: Vec<([u16; 4], [f32; 4])>,
    more: Vec<([u16; 4], [f32; 4])>,
    ties: JointTies,
}

/// Keep the four strongest exactly as before. Only a surface that needs them gets four more.
fn influences(reader: &Reader, primitive: &Primitive, count: usize, mesh: &str) -> Result<Option<Influences>> {
    let fields = primitive.attributes.keys().filter(|k| k.starts_with("JOINTS_") || k.starts_with("WEIGHTS_"));
    let sets = fields.count().div_ceil(2);
    if sets == 0 {
        return Ok(None);
    }
    // Many attributes can point at the same accessors. Bound the expanded lists as well
    // as the extra candidates kept for an eighth-place tie.
    if sets > MAX_INFLUENCES / 4 {
        return Err(Fault::new(format!("{mesh} has {sets} sets of joint weights"))
            .fix("Limit each vertex to its strongest eight influences before exporting"));
    }
    let mut all: Vec<Vec<(u16, f32)>> = vec![Vec::new(); count];
    for set in 0..sets {
        let part = |name: &str| primitive.attributes.get(&format!("{name}_{set}")).copied();
        let (Some(joints), Some(weights)) = (part("JOINTS"), part("WEIGHTS")) else {
            return Err(Fault::new(format!("{mesh} has an incomplete set of joints and weights"))
                .fix(format!("Export both JOINTS_{set} and WEIGHTS_{set}")));
        };
        let joints = reader.integers::<4>(joints, Some(count))?;
        let weights = reader.numbers::<4>(weights, Some(count))?;
        for ((list, joints), weights) in all.iter_mut().zip(joints).zip(weights) {
            if weights.iter().any(|w| !w.is_finite() || *w < 0.) {
                return Err(Fault::new(format!("{mesh} has an invalid weight in WEIGHTS_{set}"))
                    .fix("Export finite, non-negative joint weights"));
            }
            for (joint, weight) in joints.into_iter().zip(weights).filter(|(_, weight)| *weight > 0.0) {
                let joint = u16::try_from(joint).map_err(|_| {
                    Fault::new(format!("{mesh} has joint {joint} in JOINTS_{set}"))
                        .fix("Use joint numbers from 0 to 65535")
                })?;
                list.push((joint, weight));
            }
        }
    }
    let (mut many, mut dropped, mut uneven, mut loose) = (0, 0, 0, 0);
    let mut more = Vec::new();
    let mut ties = JointTies::new();
    let has_more = all.iter().any(|list| list.len() > 4);
    let reduce = |(vertex, mut list): (usize, Vec<(u16, f32)>)| {
        let whole: f32 = list.iter().map(|(_, weight)| weight).sum();
        many += usize::from(list.len() > 4);
        dropped += usize::from(list.len() > 8);
        uneven += usize::from(!list.is_empty() && (whole - 1.0).abs() > 0.02);
        // The first of equal ones stays first.
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
        // The rounding residual can turn an exact tie into an apparent winner.
        // Longer ties already have a range recorded at the fourth or eighth slot.
        let strongest = list.first().and_then(|&(_, weight)| {
            let n = list.partition_point(|&(_, w)| w == weight);
            (2..=4).contains(&n).then_some(n as u8)
        });
        let (mut four, mut eight) = (None, None);
        if has_more {
            // Decide equality before the two quartets round separately. The skin that
            // supplies the actual bindings is known only when instancing the mesh.
            let crossing = |cut: usize| {
                let weight = list.get(cut)?.1;
                (list[cut - 1].1 == weight)
                    .then(|| (list.partition_point(|&(_, w)| w > weight), list.partition_point(|&(_, w)| w >= weight)))
            };
            four = crossing(4).filter(|&(_, end)| end <= 8).map(|(start, end)| [start as u8, end as u8]);
            eight = crossing(8).map(|(start, end)| (start as u8, list[8..end].iter().map(|&(j, _)| j).collect()));
            list.truncate(8);
            let sum = list.iter().map(|(_, weight)| weight).sum::<f32>();
            let (mut joints, mut weights) = ([0; 4], [0.; 4]);
            for (i, (joint, weight)) in list.iter().skip(4).enumerate() {
                joints[i] = *joint;
                weights[i] = weight / sum;
            }
            more.push((joints, weights));
        }
        if strongest.is_some() || four.is_some() || eight.is_some() {
            ties.insert(vertex as u32, JointTie { strongest, four, eight });
        }
        list.truncate(4);
        let kept: f32 = list.iter().map(|(_, weight)| weight).sum();
        let (mut joints, mut weights) = ([0; 4], [0.0; 4]);
        for (i, (joint, weight)) in list.iter().enumerate() {
            joints[i] = *joint;
            weights[i] = weight / kept;
        }
        if !(kept > 0.0 && kept.is_finite()) {
            loose += 1;
            (joints, weights) = ([0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        (joints, weights)
    };
    let first = all.into_iter().enumerate().map(reduce).collect();
    if many > 0 {
        reader.note(format!(
            "{many} vertices of {mesh} hang on more than 4 joints, set figure.joints = 8 to use up to 8"
        ));
    }
    if dropped > 0 {
        reader.note(format!("{dropped} vertices of {mesh} hang on more than 8 joints, the strongest 8 are kept"));
    }
    if uneven > 0 {
        reader.note(format!("the weights of {uneven} vertices of {mesh} did not add up to 1 and were scaled"));
    }
    if loose > 0 {
        reader.note(format!("{loose} vertices of {mesh} hang on no joint and follow the first one"));
    }
    Ok(Some(Influences { first, more, ties }))
}

impl Streams {
    pub(super) fn add_mesh(&mut self, reader: &Reader, index: usize, mesh: &SourceMesh) -> Result<Mesh> {
        let mut surfaces = Vec::with_capacity(mesh.primitives.len());
        let mut first = Vec::new();
        let targets = mesh.primitives.iter().map(|p| p.targets.len()).max().unwrap_or(0);
        for primitive in &mesh.primitives {
            let start = self.offsets.len() as u32;
            if let Some(surface) = self.add_surface(reader, primitive, &mesh.name)? {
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

    fn add_surface(&mut self, reader: &Reader, primitive: &Primitive, mesh: &str) -> Result<Option<Surface>> {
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
        let Some(mut from) = Vertices::read(reader, primitive, mesh)? else { return Ok(None) };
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
        if let Some(own) = &from.influences {
            let first = (self.influences.len() / 16) as u32;
            self.ties.extend(own.ties.iter().map(|(&i, tie)| (first + i, tie.clone())));
            if !own.more.is_empty() {
                self.more.resize(self.influences.len(), 0);
                self.more.extend(own.more.iter().flat_map(|row| influence_code(row, false)));
            }
            self.influences.extend(own.first.iter().flat_map(|row| influence_code(row, true)));
        } else {
            self.influences.resize(self.influences.len() + 16 * count, 0);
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
        model.eight_joints = !self.more.is_empty();
        model.joint_ties = self.ties;
        if self.bends {
            data.extend(self.influences);
        }
        if model.eight_joints {
            let mut more = self.more;
            more.resize(16 * model.vertices as usize, 0);
            data.extend(more);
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
fn influence_code((joints, weights): &([u16; 4], [f32; 4]), first: bool) -> [u8; 16] {
    let mut code = weights.map(|w| (w * 65535.0).round() as u16);
    // The second quartet stores its share of all eight, the first sums to one on its own.
    if first {
        code[0] = 65535 - code[1..].iter().fold(0u16, |sum, w| sum.saturating_add(*w));
    }
    let [a, b, c, d] = *joints;
    bytemuck::cast([a, b, c, d, code[0], code[1], code[2], code[3]].map(u16::to_le))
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
    // The original header had no fields for extra influences or tie breaking. Each
    // stream follows the previous one immediately, including the final morph and key.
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
    assert!(model.extra_influence_data().is_empty());
    assert_eq!(model.offset_data(), offset);
    assert_eq!(model.keys(), [0.75]);
    assert_eq!(serde_json::to_value(&model).unwrap(), header);
    Ok(())
}

#[test]
fn skin_keeps_exact_strongest_ties_in_a_single_quartet() -> Result<()> {
    use crate::{Asset, read_gltf};
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{}],
        "skins":[{"joints":[1,2,3,4]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}},
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}]}],
        "buffers":[{"uri":"points.bin","byteLength":60}],
        "bufferViews":[{"buffer":0,"byteLength":60,"byteStride":20}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":3,"normalized":true}]
    }"#;
    let mut data = Vec::new();
    let weights = [[100, 100, 35, 20], [80, 80, 80, 15], [64; 4]];
    for (p, w) in [Vec3::ZERO, Vec3::UP, Vec3::RIGHT].into_iter().zip(weights) {
        data.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        data.extend([2, 3, 1, 0]);
        data.extend(w);
    }
    let model = read_gltf("ties.gltf", text, |_| Some(data.clone()))?.model;
    let model = Model::decode("", &model.encode()?)?;
    let surfaces = &model.meshes[0].surfaces;
    let joints = model.joints();
    assert_eq!(model.tied_quartets(&surfaces[0], &joints).count(), 0);
    let surface = &surfaces[1];
    // Flattening the face reverses the last two corners.
    assert_eq!(
        model.tied_quartets(surface, &joints).collect::<Vec<_>>(),
        [(0, [2, 3, 1, 0]), (1, [0, 1, 2, 3]), (2, [1, 2, 3, 0])]
    );
    assert!(model.influences(surface).iter().all(|(j, _)| *j == [2, 3, 1, 0]));
    assert_eq!(model.influence_data().len(), 6 * 16);
    assert!(model.extra_influence_data().is_empty());
    assert!(model.influences8(surface).is_empty());
    assert!(model.influences8_for(surface, &model.joints()).is_empty());
    for n in [0, 1, 5] {
        let mut bad = model.clone();
        bad.joint_ties.get_mut(&surface.first_vertex).unwrap().strongest = Some(n);
        assert!(!bad.checked().unwrap_err().fix.is_empty());
    }
    Ok(())
}

#[test]
fn skin_keeps_eighth_place_ties_across_sets_for_each_palette() -> Result<()> {
    use crate::{Asset, read_gltf};
    let text = r#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{},{},{},{},{},{"mesh":0,"skin":1}],
        "skins":[{"joints":[1,2,3,4,5,6,7,8,9]},{"joints":[1,2,3,4,5,6,7,9,8]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}},
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4,
            "JOINTS_2":5,"WEIGHTS_2":6}}]}],
        "buffers":[{"uri":"points.bin","byteLength":108}],
        "bufferViews":[{"buffer":0,"byteLength":108,"byteStride":36}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":3,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":3,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":28,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":32,"count":3,"normalized":true}]
    }"#;
    let mut data = Vec::new();
    for (point, a, b) in [(Vec3::ZERO, 7, 8), (Vec3::RIGHT, 8, 7)] {
        data.extend(point.to_array().into_iter().flat_map(f32::to_le_bytes));
        data.extend([0, 1, 2, 3, 31, 31, 31, 31, 4, 5, 6, a, 31, 31, 31, 19, b, 0, 0, 0, 19, 0, 0, 0]);
    }
    // A tie across all three sets still leaves the original four untouched.
    data.extend(Vec3::UP.to_array().into_iter().flat_map(f32::to_le_bytes));
    data.extend([8, 7, 6, 5, 28, 28, 28, 28, 4, 3, 2, 1, 28, 28, 28, 28, 0, 0, 0, 0, 28, 0, 0, 0]);
    let read = |source: &str| read_gltf("ties.gltf", source.as_bytes(), |_| Some(data.clone())).map(|g| g.model);
    let model = read(text)?;
    let model = Model::decode("", &model.encode()?)?;
    let surface = &model.meshes[0].surfaces[1];
    let short = read(&text.replace(",\n            \"JOINTS_2\":5,\"WEIGHTS_2\":6", ""))?;
    assert_eq!(short.joint_ties[&surface.first_vertex].four, Some([0, 7]));
    let first = &model.joint_ties[&surface.first_vertex];
    assert_eq!(first.four, Some([0, 7]));
    assert_eq!(first.eight, Some((7, vec![8])));
    let all = &model.joint_ties[&(surface.first_vertex + 1)];
    assert_eq!(all.four, None);
    assert_eq!(all.eight, Some((0, vec![0])));
    assert_eq!(model.influence_data(), short.influence_data());
    assert_eq!(model.influences(surface), short.influences(surface));
    assert_eq!(model.influences(surface)[1].0, [8, 7, 6, 5]);
    let joints = model.joints();
    let a = model.influences8(surface);
    let b = model.influences8_for(surface, &joints[9..]);
    for ((j, w), (k, v)) in a.iter().zip(&b) {
        assert_eq!(*j, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(*k, [0, 1, 2, 3, 4, 5, 6, 8]);
        assert_eq!(w, v);
    }
    assert_eq!(a[0], a[2]);
    assert!((a[0].1[7] - 19. / 236.).abs() < 1. / 65535.);
    // A smaller ninth weight must never displace the eighth, even if its binding comes first.
    let mut distinct = data.clone();
    for row in distinct.chunks_exact_mut(36) {
        row[16..20].copy_from_slice(&[40, 37, 34, 32]);
        row[24..28].copy_from_slice(&[30, 27, 23, 19]);
        row[32] = 18;
    }
    let close = read_gltf("ties.gltf", text.as_bytes(), |_| Some(distinct.clone()))?.model;
    let rows = close.influences8(surface);
    assert_eq!([rows[0].0[7], rows[2].0[7]], [7, 8]);
    let header = serde_json::to_value(&close).unwrap();
    assert!(header.get("joint_ties").is_none());
    assert_eq!(header["extra_influences"], true);
    let broken = |four, eight| {
        let mut bad = model.clone();
        bad.joint_ties.insert(surface.first_vertex, JointTie { strongest: None, four, eight });
        assert!(!bad.checked().unwrap_err().fix.is_empty());
    };
    broken(None, None);
    broken(Some([4, 5]), None);
    broken(Some([3, 4]), None);
    broken(Some([3, 9]), None);
    broken(Some([2, 6]), Some((5, vec![0])));
    broken(None, Some((8, vec![0])));
    broken(None, Some((7, vec![9])));
    broken(None, Some((7, vec![0; MAX_INFLUENCES])));
    let repeated = (3..=MAX_INFLUENCES / 4).map(|i| format!(r#","JOINTS_{i}":1,"WEIGHTS_{i}":2"#)).collect::<String>();
    let many = text.replace(r#""WEIGHTS_2":6"#, &format!(r#""WEIGHTS_2":6{repeated}"#));
    let fault = read(&many).unwrap_err();
    assert!(fault.cause.contains("sets of joint weights") && !fault.fix.is_empty());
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
    assert!(serde_json::to_value(&plain).unwrap().get("joint_ties").is_none());
    assert!(plain.extra_influence_data().is_empty());
    assert_eq!(plain.influence_data().len(), 12 * 16);
    assert_eq!(model.influence_data().len(), 12 * 16);
    assert_eq!(model.extra_influence_data().len(), 12 * 16);
    assert_eq!(model.influences(ordinary), plain.influences(ordinary));
    let range = ordinary.first_vertex as usize * 16..after.first_vertex as usize * 16;
    assert_eq!(model.influence_data()[range.clone()], plain.influence_data()[range.clone()]);
    assert!(model.extra_influence_data()[range].iter().all(|&b| b == 0));
    let row = surface.first_vertex as usize + 1;
    let ids = |stream: &[u8]| -> [u16; 4] {
        let bytes = stream.chunks_exact(16).nth(row).unwrap();
        std::array::from_fn(|i| u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]))
    };
    assert_eq!(ids(model.influence_data()), [4, 0, 1, 2]);
    assert_eq!(ids(model.extra_influence_data()), [5, 3, 6, 7]);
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
    let start = broken.data.len() - broken.extra_influence_data().len();
    let extra = start + 16 * surface.first_vertex as usize + 8;
    broken.data[extra..extra + 8].fill(255);
    assert!(broken.checked().unwrap_err().cause.contains("extra weights"));
    let missing = source.replace(",\"WEIGHTS_1\":4", "");
    assert!(read(&missing, &data).unwrap_err().fix.contains("WEIGHTS_1"));
    let gap = source.replace("JOINTS_1", "JOINTS_2").replace("WEIGHTS_1", "WEIGHTS_2");
    assert!(read(&gap, &data).unwrap_err().fix.contains("JOINTS_1"));
    let twelve = source.replace("\"WEIGHTS_1\":4", "\"WEIGHTS_1\":4,\"JOINTS_2\":3,\"WEIGHTS_2\":4");
    let twelve = read(&twelve, &data)?.model;
    assert!(twelve.notes.iter().any(|s| s.contains("strongest 8")));
    assert_eq!(twelve.influences8(surface)[0].0, [4, 4, 0, 1, 2, 5, 5, 3]);
    data[23] = 8;
    let fault = read(source, &data).unwrap_err();
    assert!(fault.cause.contains("joint") && !fault.fix.is_empty());
    Ok(())
}
