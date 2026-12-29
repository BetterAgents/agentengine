//! What a model can have beyond shapes and plain materials: skins, animations, morph targets, lights
//! and richer surfaces. All of it is optional, and a model without it is stored as if it did not exist.
use crate::model::{Mesh, Model, Surface};
use agentengine_core::{Fault, Result, Transform3D, Vec3};
use serde::{Deserialize, Serialize};

/// The bones that bend some meshes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Skin {
    pub name: String,
    /// The nodes whose mesh it bends. Where such a node stands does not matter, only its joints do.
    pub nodes: Vec<u32>,
    /// The nodes that are its joints, in the order the vertices count them.
    pub joints: Vec<u32>,
    /// From the space of the mesh into that of each joint, in the pose the mesh was made in.
    pub inverse_binds: Vec<Transform3D>,
}

/// A recorded movement of nodes and morph targets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Animation {
    pub name: String,
    /// The time of the last key, in seconds.
    pub length: f32,
    pub channels: Vec<Channel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
}

/// Something that happens at a time of an animation, such as a footstep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// In seconds.
    pub time: f32,
    pub name: String,
}

/// The keys of one property of one node. `times` and `values` say where they begin in [`Model::keys`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub node: u32,
    pub path: Path,
    pub interpolation: Interpolation,
    pub count: u32,
    pub times: u32,
    /// Per key 3 numbers for a translation or scale, 4 for a rotation, one per morph target for weights,
    /// and with [`Interpolation::Cubic`] that three times: tangent before, value, tangent after.
    pub values: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Translation,
    Rotation,
    Scale,
    Weights,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    Step,
    Linear,
    Cubic,
}

/// Other shapes of a mesh that are added to it by weight, such as a smile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Morph {
    pub mesh: u32,
    pub names: Vec<String>,
    /// How much of each there is at rest.
    pub weights: Vec<f32>,
    /// Where the offsets of each surface begin, for [`Model::morph_offsets`].
    pub first: Vec<u32>,
}

/// How a surface looks beyond [`crate::Material`]. Colours are linear here, as glTF has them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Finish {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<[f32; 3]>,
    /// Multiplied with `emission`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission_image: Option<String>,
    /// Roughness in green and metallic in blue, multiplied with the numbers of the material.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_roughness_image: Option<String>,
    /// Shade from the surroundings in red, and how much of it counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion_image: Option<(String, f32)>,
    /// The occlusion image uses the second texture coordinates.
    #[serde(default, skip_serializing_if = "is_false")]
    pub occlusion_uv2: bool,
    #[serde(default, skip_serializing_if = "Alpha::is_opaque")]
    pub alpha: Alpha,
    #[serde(default, skip_serializing_if = "is_false")]
    pub double_sided: bool,
    /// Shown in its colour, without light.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unlit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<UvTransform>,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alpha {
    #[default]
    Opaque,
    /// A pixel with less alpha than this is not there.
    Mask(f32),
    Blend,
}

impl Alpha {
    fn is_opaque(&self) -> bool {
        *self == Self::Opaque
    }
}

/// Moves the image on the surface: scaled first, then turned, then moved.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct UvTransform {
    pub offset: [f32; 2],
    /// Counter-clockwise, in radians.
    pub rotation: f32,
    pub scale: [f32; 2],
}

/// A light at a node, shining along its -Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub node: u32,
    pub name: String,
    pub kind: LightKind,
    /// Linear.
    pub color: [f32; 3],
    /// Candela, or lux for a sun.
    pub intensity: f32,
    /// Where it ends, in metres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    Directional,
    Point,
    /// Half angles in radians: up to the first it is bright, after the second dark.
    Spot(f32, f32),
}

/// One entry of the list of matrices that bend a model. See [`Model::joints`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Joint {
    pub node: u32,
    pub inverse_bind: Transform3D,
}

impl Joint {
    /// The same binding can occupy different slots in different skins of a model.
    pub fn binding(&self) -> (u32, [[u32; 3]; 4]) {
        let [a, b, c] = self.inverse_bind.basis.rows;
        let bits = |v: Vec3| v.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
        (self.node, [a, b, c, self.inverse_bind.origin].map(bits))
    }
}

/// Equal source weights can round differently. Keep only the ties that affect
/// the strongest joint or which joints survive a cutoff.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct JointTie {
    /// Number tied for first, only when the tie ends within the first quartet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strongest: Option<u8>,
    /// Half-open range in the eight stored slots. A tie spanning both cuts uses `eight` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub four: Option<[u8; 2]>,
    /// First tied slot and the candidates beyond the eighth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eight: Option<(u8, Vec<u16>)>,
}

pub(crate) type JointTies = std::collections::BTreeMap<u32, JointTie>;
pub(crate) const MAX_INFLUENCES: usize = 256;

impl JointTie {
    fn quartet_ranges(&self) -> [std::ops::Range<u8>; 2] {
        let start = self.four.map(|[start, _]| start).or_else(|| self.eight.as_ref().map(|(start, _)| *start));
        [0..self.strongest.unwrap_or(0), start.unwrap_or(4).min(4)..4]
    }

    fn cutoffs(&self, joints: &mut [u16; 8], palette: &[Joint], tied: &mut Vec<u16>) {
        let binding = |&i: &u16| (palette.get(usize::from(i)).map(Joint::binding), i);
        if let Some([start, end]) = self.four {
            joints[usize::from(start)..usize::from(end)].sort_unstable_by_key(binding);
        }
        if let Some((start, extra)) = &self.eight {
            let slots = &mut joints[usize::from(*start)..];
            tied.clear();
            tied.extend_from_slice(slots);
            tied.extend_from_slice(extra);
            tied.sort_unstable_by_key(binding);
            slots.copy_from_slice(&tied[..slots.len()]);
        }
    }
}

#[test]
fn skin_keeps_independent_source_ties_in_the_first_four_slots() {
    let groups = |strongest, four, eight: Option<u8>| {
        JointTie { strongest, four, eight: eight.map(|start| (start, vec![8])) }.quartet_ranges()
    };
    assert_eq!(groups(Some(2), Some([3, 5]), None), [0..2, 3..4]);
    assert_eq!(groups(Some(3), None, Some(3)), [0..3, 3..4]);
    assert_eq!(groups(None, Some([1, 7]), Some(7)), [0..0, 1..4]);
    assert_eq!(groups(None, None, Some(0)), [0..0, 0..4]);
    assert_eq!(groups(None, None, Some(7)), [0..0, 4..4]);
}

fn quartet(row: &[u8; 16]) -> ([u16; 4], [f32; 4]) {
    let [a, b, c, d, w, x, y, z] = bytemuck::pod_read_unaligned::<[u16; 8]>(row).map(u16::from_le);
    ([a, b, c, d], [w, x, y, z].map(|n| f32::from(n) / 65535.0))
}

impl Model {
    /// Everything that can move the vertices of this model, in the order of the matrices for drawing:
    /// the joints of each skin, then one entry for each node with a mesh, for meshes that move as a whole.
    ///
    /// The matrix for entry `i` is `place of joints[i].node in the model * joints[i].inverse_bind`.
    pub fn joints(&self) -> Vec<Joint> {
        let skins = self.skins.iter().flat_map(|skin| {
            let binds = skin.joints.iter().zip(&skin.inverse_binds);
            binds.map(|(node, bind)| Joint { node: *node, inverse_bind: *bind })
        });
        let meshes = self.nodes.iter().enumerate().filter(|(_, node)| node.mesh.is_some());
        let meshes = meshes.map(|(node, _)| Joint { node: node as u32, inverse_bind: Transform3D::IDENTITY });
        skins.chain(meshes).collect()
    }

    /// Where the vertices of the mesh at `node` count their joints from in [`Self::joints`], and the entry
    /// that moves it as a whole. The first is missing if no skin bends it.
    pub fn joints_of(&self, node: u32) -> (Option<u32>, u32) {
        let mut first = 0;
        let mut found = None;
        for skin in &self.skins {
            if found.is_none() && skin.nodes.contains(&node) {
                found = Some(first);
            }
            first += skin.joints.len() as u32;
        }
        let before = self.nodes.iter().take(node as usize).filter(|n| n.mesh.is_some()).count();
        (found, first + before as u32)
    }

    /// Per vertex of a surface up to four joints of its skin with their weights. The weights add up to
    /// one, or are all zero where nothing bends the surface. Empty if the model has none.
    pub fn influences(&self, surface: &Surface) -> Vec<([u16; 4], [f32; 4])> {
        if !self.bends {
            return Vec::new();
        }
        let start = surface.first_vertex as usize;
        let rows = self.influence_data().as_chunks::<16>().0;
        rows[start..start + surface.vertices as usize].iter().map(quartet).collect()
    }

    /// Only the vertices where exact source ties affect the strongest or fourth joint.
    /// Their four IDs in binding order within each tie, using the palette of [`Self::influences8_for`].
    pub fn tied_quartets<'a>(
        &'a self,
        surface: &Surface,
        palette: &'a [Joint],
    ) -> impl Iterator<Item = (usize, [u16; 4])> + 'a {
        self.tied_quartet_groups(surface, palette).map(|(i, ids, _)| (i, ids))
    }

    /// As [`Self::tied_quartets`], with the exact source ties inside the quartet.
    /// The first range ties for strongest, the second extends beyond fourth
    /// place. Either range can be empty. A single tie spanning both uses the second.
    pub fn tied_quartet_groups<'a>(
        &'a self,
        surface: &Surface,
        palette: &'a [Joint],
    ) -> impl Iterator<Item = (usize, [u16; 4], [std::ops::Range<u8>; 2])> + 'a {
        let first = surface.first_vertex;
        let rows = self.influence_data().as_chunks::<16>().0;
        let extra_rows = self.extra_influence_data().as_chunks::<16>().0;
        let mut tied = Vec::new();
        self.joint_ties.range(first..first + surface.vertices).filter_map(move |(&vertex, tie)| {
            if tie.strongest.is_none() && tie.four.is_none() && tie.eight.as_ref().is_none_or(|(start, _)| *start >= 4)
            {
                return None;
            }
            let i = vertex as usize;
            let first_four = quartet(&rows[i]).0;
            let extra = extra_rows.get(i).map_or([0; 4], |r| quartet(r).0);
            let mut joints = bytemuck::cast([first_four, extra]);
            tie.cutoffs(&mut joints, palette, &mut tied);
            if let Some(n) = tie.strongest {
                joints[..usize::from(n)]
                    .sort_unstable_by_key(|&j| (palette.get(usize::from(j)).map(Joint::binding), j));
            }
            Some(((vertex - first) as usize, std::array::from_fn(|k| joints[k]), tie.quartet_ranges()))
        })
    }

    /// As [`Self::influences`], with up to eight joints. The first skin of this surface
    /// breaks ties across fourth and eighth place. Empty for models without a second quartet.
    pub fn influences8(&self, surface: &Surface) -> Vec<([u16; 8], [f32; 8])> {
        if !self.eight_joints || self.joint_ties.is_empty() {
            return self.quartets(surface);
        }
        let first = self.nodes.iter().enumerate().find_map(|(i, node)| {
            let mesh = self.meshes.get(node.mesh? as usize)?;
            mesh.surfaces.iter().any(|s| s.first_vertex == surface.first_vertex).then(|| self.joints_of(i as u32).0)?
        });
        let joints = self.joints();
        self.influences8_for(surface, first.map_or(&[], |i| &joints[i as usize..]))
    }

    /// The eight strongest for one skin. Pass the slice of [`Self::joints`] starting at
    /// its first matrix from [`Self::joints_of`]. The first four IDs also resolve exact
    /// fourth-place ties for this palette. [`Self::influences`] keeps the original order.
    pub fn influences8_for(&self, surface: &Surface, palette: &[Joint]) -> Vec<([u16; 8], [f32; 8])> {
        let mut rows = self.quartets(surface);
        if rows.is_empty() {
            return rows;
        }
        let first = surface.first_vertex;
        let mut tied = Vec::new();
        for (&vertex, tie) in self.joint_ties.range(first..first + surface.vertices) {
            let joints = &mut rows[(vertex - first) as usize].0;
            tie.cutoffs(joints, palette, &mut tied);
        }
        rows
    }

    fn quartets(&self, surface: &Surface) -> Vec<([u16; 8], [f32; 8])> {
        if !self.eight_joints {
            return Vec::new();
        }
        let range = surface.first_vertex as usize..(surface.first_vertex + surface.vertices) as usize;
        let first = self.influence_data().as_chunks::<16>().0;
        let second = self.extra_influence_data().as_chunks::<16>().0;
        first[range.clone()]
            .iter()
            .zip(&second[range])
            .map(|(first, second)| {
                let (j, w) = quartet(first);
                let (k, extra) = quartet(second);
                // The first quartet stands on its own for the four-joint path. The second is
                // stored as its share of the full eight. Give the first the rest.
                let left = 1. - extra.iter().sum::<f32>();
                (bytemuck::cast([j, k]), bytemuck::cast([w.map(|v| v * left), extra]))
            })
            .collect()
    }

    /// The asset paths of all images that its materials use, sorted, each once.
    pub fn images(&self) -> Vec<&str> {
        let plain = self.materials.iter().flat_map(|m| m.image.iter().chain(m.normal_map.iter().map(|(path, _)| path)));
        let rich = self.finishes.iter().flat_map(|f| {
            let occlusion = f.occlusion_image.iter().map(|(path, _)| path);
            f.emission_image.iter().chain(&f.metallic_roughness_image).chain(occlusion)
        });
        plain.chain(rich).map(String::as_str).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
    }

    pub fn morph(&self, mesh: u32) -> Option<&Morph> {
        self.morphs.iter().find(|morph| morph.mesh == mesh)
    }

    /// How a morph target moves each vertex of a surface, and how it changes its normal.
    pub fn morph_offsets(&self, morph: &Morph, surface: usize, target: usize) -> Vec<(Vec3, Vec3)> {
        let vertices = self.meshes[morph.mesh as usize].surfaces[surface].vertices as usize;
        let first = morph.first[surface] as usize + target * vertices;
        let rows = &self.offset_data().as_chunks::<24>().0[first..first + vertices];
        let read = |row: &[u8; 24]| {
            let [x, y, z, a, b, c]: [f32; 6] = bytemuck::pod_read_unaligned(row);
            (Vec3::new(x, y, z), Vec3::new(a, b, c))
        };
        rows.iter().map(read).collect()
    }

    /// The times and values of all animations. A [`Channel`] says where its own are.
    pub fn keys(&self) -> Vec<f32> {
        self.key_data().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    pub fn animation(&self, name: &str) -> Option<&Animation> {
        self.animations.iter().find(|animation| animation.name == name)
    }

    /// Tangents with the sign of the bitangent, for normal maps: those of the file, or else computed from
    /// the texture coordinates.
    pub fn tangents_of(&self, surface: &Surface) -> Vec<[f32; 4]> {
        let stored = self.stored_tangents(surface);
        if stored.iter().any(|t| *t != [0; 2]) {
            return stored.into_iter().map(crate::model::tangent_decode).collect();
        }
        let corners = self.corners(surface.first_index, surface.indices);
        tangents(&self.points(surface), &self.directions(surface), &self.uvs(surface), &corners)
    }

    /// Make sure that no later access to what this file describes can leave its data.
    pub(crate) fn check_figure(&self) -> Result<()> {
        let bad = |what: String| Err(Fault::new(what).fix("export the model again"));
        let nodes = self.nodes.len();
        if self.eight_joints && !self.bends {
            return bad("eight joints per vertex but no stream of joints".into());
        }
        for (&vertex, tie) in &self.joint_ties {
            let last = tie.eight.as_ref().map_or(8, |(start, _)| *start);
            let cut = tie.four.is_some() || tie.eight.is_some();
            let end = tie.four.map_or(last, |[start, _]| start);
            if !self.bends
                || vertex >= self.vertices
                || (cut && !self.eight_joints)
                || (!cut && tie.strongest.is_none())
                || tie.strongest.is_some_and(|n| !(2..=4).contains(&n) || n > end)
                || tie.four.is_some_and(|[start, end]| start >= 4 || end <= 4 || end > last)
                || tie
                    .eight
                    .as_ref()
                    .is_some_and(|(start, extra)| *start >= 8 || extra.is_empty() || extra.len() > MAX_INFLUENCES - 8)
            {
                return bad(format!("invalid tied joints at vertex {vertex}"));
            }
        }
        for skin in &self.skins {
            if skin.joints.len() != skin.inverse_binds.len()
                || skin.joints.iter().chain(&skin.nodes).any(|node| *node as usize >= nodes)
                || skin.nodes.iter().any(|node| self.nodes[*node as usize].mesh.is_none())
            {
                return bad(format!("skin {} refers to something that is not there", skin.name));
            }
            let meshes =
                skin.nodes.iter().filter_map(|node| self.meshes.get(self.nodes[*node as usize].mesh? as usize));
            for surface in meshes.flat_map(|mesh: &Mesh| &mesh.surfaces) {
                let missing = |j: &u16| *j as usize >= skin.joints.len();
                let invalid = if self.eight_joints {
                    let rows = self.quartets(surface);
                    if rows.iter().any(|(_, w)| w.iter().any(|v| *v < 0.) || w[4..].iter().sum::<f32>() > 1.) {
                        return bad(format!("the extra weights of skin {} add up to more than one", skin.name));
                    }
                    let first = surface.first_vertex;
                    rows.iter().any(|(j, _)| j.iter().any(missing))
                        || self
                            .joint_ties
                            .range(first..first + surface.vertices)
                            .any(|(_, tie)| tie.eight.as_ref().is_some_and(|(_, j)| j.iter().any(missing)))
                } else {
                    self.influences(surface).iter().any(|(j, _)| j.iter().any(missing))
                };
                if invalid {
                    return bad(format!("a vertex names a joint that skin {} does not have", skin.name));
                }
            }
        }
        for morph in &self.morphs {
            let Some(mesh) = self.meshes.get(morph.mesh as usize) else {
                return bad("a morph target of a mesh that is not there".into());
            };
            let fits = |(surface, first): (&Surface, &u32)| {
                let size = u64::from(surface.vertices) * morph.names.len() as u64;
                u64::from(*first) + size <= u64::from(self.offsets)
            };
            if morph.first.len() != mesh.surfaces.len()
                || morph.weights.len() != morph.names.len()
                || !mesh.surfaces.iter().zip(&morph.first).all(fits)
            {
                return bad(format!("the morph targets of {} are out of range", mesh.name));
            }
        }
        for animation in &self.animations {
            for channel in &animation.channels {
                let width = match channel.path {
                    Path::Rotation => 4,
                    Path::Translation | Path::Scale => 3,
                    Path::Weights => self.targets_of(channel.node),
                };
                let width = width as u64 * if channel.interpolation == Interpolation::Cubic { 3 } else { 1 };
                let ends = [
                    u64::from(channel.times) + u64::from(channel.count),
                    u64::from(channel.values) + u64::from(channel.count) * width,
                ];
                if channel.node as usize >= nodes
                    || channel.count == 0
                    || ends.iter().any(|end| *end > u64::from(self.keys))
                {
                    return bad(format!("a channel of animation {} is out of range", animation.name));
                }
            }
        }
        if self.lights.iter().any(|light| light.node as usize >= nodes)
            || !(self.finishes.is_empty() || self.finishes.len() == self.materials.len())
        {
            return bad("a light or finish of something that is not there".into());
        }
        Ok(())
    }

    /// How many morph targets the mesh at a node has.
    pub fn targets_of(&self, node: u32) -> usize {
        let mesh = self.nodes.get(node as usize).and_then(|node| node.mesh);
        mesh.and_then(|mesh| self.morph(mesh)).map_or(0, |morph| morph.names.len())
    }
}

/// The direction in which the texture runs to the right at each vertex, averaged over its faces by area.
fn tangents(points: &[Vec3], normals: &[Vec3], uvs: &[agentengine_core::Vec2], corners: &[u32]) -> Vec<[f32; 4]> {
    let mut along = vec![[0.0f32; 3]; points.len()];
    let mut across = vec![[0.0f32; 3]; points.len()];
    for face in corners.as_chunks::<3>().0 {
        let [a, b, c] = face.map(|i| i as usize);
        let (p, q) = (points[b] - points[a], points[c] - points[a]);
        let (s, t) = (uvs[b] - uvs[a], uvs[c] - uvs[a]);
        let area = s.x * t.y - t.x * s.y;
        // A face without texture space says nothing, and dividing only by the sign weighs by area.
        let sign = if area > 0.0 {
            1.0
        } else if area < 0.0 {
            -1.0
        } else {
            continue;
        };
        let u = [p.x * t.y - q.x * s.y, p.y * t.y - q.y * s.y, p.z * t.y - q.z * s.y];
        let v = [q.x * s.x - p.x * t.x, q.y * s.x - p.y * t.x, q.z * s.x - p.z * t.x];
        for i in [a, b, c] {
            for k in 0..3 {
                along[i][k] += u[k] * sign;
                across[i][k] += v[k] * sign;
            }
        }
    }
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross =
        |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let one = |(i, normal): (usize, &Vec3)| {
        let n = [normal.x, normal.y, normal.z];
        let slope = dot(n, along[i]);
        let mut t = [0, 1, 2].map(|k| along[i][k] - n[k] * slope);
        if dot(t, t) <= 1e-20 {
            // Any direction in the plane is as good as another.
            let axis = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            t = cross(n, axis);
        }
        let length = dot(t, t).sqrt();
        let t = t.map(|k| k / length);
        [t[0], t[1], t[2], if dot(cross(n, t), across[i]) < 0.0 { -1.0 } else { 1.0 }]
    };
    normals.iter().enumerate().map(one).collect()
}
