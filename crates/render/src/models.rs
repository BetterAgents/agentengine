//! Models of `agentengine-assets` as meshes, skins and materials.
//!
//! ```no_run
//! use agentengine_assets::{Assets, Model};
//! use agentengine_render::{Scene, Texture, models};
//! # fn main() -> agentengine_core::Result<()> {
//! # let assets = Assets::open("cooked")?;
//! let model = assets.get::<Model>("fox.glb")?;
//! let images = |path: &str| models::texture(&*assets.get(path)?);
//! let materials = models::materials(&model, images)?;
//!
//! let mut scene = Scene::new();
//! // For something that stands still: one mesh, for `Mesh` and `MultiMesh`.
//! scene.add(models::mesh(&model, &materials)?);
//! // For what moves: the skin once, and a figure for each entity.
//! let figure = models::skin(&model, &materials)?.figure();
//! scene.add(figure.mesh());
//! // `let shown = poses.figure(entity, weight)` comes from `agentengine-animation`.
//! # struct Shown { matrices: Vec<agentengine_core::Transform3D>, morphs: Vec<f32> }
//! # let shown = Shown { matrices: vec![], morphs: vec![] };
//! figure.pose(&shown.matrices, &shown.morphs)?;
//! # Ok(())
//! # }
//! ```
use crate::{
    Bends, Declaration, Light, Lod, Material, Mesh, Pixels, Shaders, Skin, Spot, Surface, Texture, params,
    skin::{Alternates, Blend, Influences},
};
use agentengine_assets::{Alpha, Finish, Joint, LightKind, Model};
use agentengine_core::{Color, Fault, Result, Transform3D, Vec3, Vec4};
use std::collections::{HashMap, HashSet};
use std::path::Path;

macro_rules! looks {
    ($($(#[$note:meta])* $name:ident($shader:literal)),+) => {$(
        params! {
            $(#[$note])*
            pub struct $name($shader) {
                albedo: Color = Color::WHITE,
                emission: Color = Color::BLACK,
                /// The fourth number is how much of the surface is gone, in a pattern of pixels.
                uv_x: Vec4 = Vec4::new(1., 0., 0., 0.),
                uv_y: Vec4 = Vec4::new(0., 1., 0., 0.),
                metallic: f32 = 0.,
                roughness: f32 = 1.,
                normal_scale: f32 = 1.,
                /// How much of the image of the shade counts.
                occlusion: f32 = 1.,
                /// A pixel with less alpha is not there.
                alpha_cut: f32 = 0.,
                normal_enabled: bool = false,
                occlusion_uv2: bool = false,
                double_sided: bool = false,
                unlit: bool = false,
                albedo_texture: Texture = white,
                normal_texture: Texture = white,
                /// Roughness in green and metal in blue.
                metal_texture: Texture = white,
                occlusion_texture: Texture = white,
                emission_texture: Texture = white,
            }
        }
    )+};
}
looks! {
    /// A solid surface with the images that glTF knows.
    Look("model"),
    /// The same, seen from both sides.
    DoubleLook("model_double"),
    /// With holes where the alpha is below `alpha_cut`.
    CutLook("model_cut"),
    /// Mixed with what is behind it.
    BlendLook("model_blend"),
    /// `Look` under soft light, see [`soft_material`].
    SoftLook("soft_model"),
    /// `DoubleLook` under soft light.
    SoftDoubleLook("soft_model_double"),
    /// `CutLook` under soft light.
    SoftCutLook("soft_model_cut"),
    /// `BlendLook` under soft light.
    SoftBlendLook("soft_model_blend")
}

macro_rules! from_look {
    ($name:ident, $($field:ident)+) => {
        impl From<Look> for $name {
            fn from(look: Look) -> Self {
                let Look { $($field),+ } = look;
                Self { $($field),+ }
            }
        }
    };
    ($($name:ident)+) => {$(
        from_look! {
            $name, albedo emission uv_x uv_y metallic roughness normal_scale occlusion alpha_cut normal_enabled
            occlusion_uv2 double_sided unlit albedo_texture normal_texture metal_texture occlusion_texture
            emission_texture
        }
    )+};
}
from_look! { DoubleLook CutLook BlendLook SoftLook SoftDoubleLook SoftCutLook SoftBlendLook }

/// Declare the shaders of all models, so that none has to be compiled later. Call it before
/// [`crate::Renderer::preload`].
pub fn shaders(shaders: &mut Shaders, folder: impl AsRef<Path>) -> Result<()> {
    let all = [
        Declaration::of::<Look>(),
        Declaration::of::<DoubleLook>(),
        Declaration::of::<CutLook>(),
        Declaration::of::<BlendLook>(),
    ];
    shaders.load_many(folder.as_ref(), &all)
}

/// A cooked image. Meshes that share it should share this texture, so keep it.
pub fn texture(image: &agentengine_assets::Texture) -> Result<Texture> {
    let format = image.format.into();
    let size = [image.width, image.height, image.layers];
    let kind = if image.layers > 1 { crate::TextureKind::Array } else { crate::TextureKind::D2 };
    // The cooker and the card both take all levels of one layer before the next layer.
    let bytes = image.data().to_vec();
    Texture::mipmapped(Pixels { size, kind, format, bytes }, image.levels)
}

/// One material for each of the model. `images` gives the texture for an asset path. Change what you like in
/// the result before the meshes are made.
pub fn materials(model: &Model, mut images: impl FnMut(&str) -> Result<Texture>) -> Result<Vec<Material>> {
    let mut known: HashMap<String, Texture> = HashMap::new();
    let mut image = |path: &str| -> Result<Texture> {
        if !known.contains_key(path) {
            known.insert(path.to_owned(), images(path)?);
        }
        Ok(known[path].clone())
    };
    let one = |i| {
        let (look, alpha) = look(model, i, &mut image)?;
        Ok(match alpha {
            Alpha::Mask(_) => Material::new(CutLook::from(look)),
            Alpha::Blend => Material::new(BlendLook::from(look)),
            Alpha::Opaque if look.double_sided => Material::new(DoubleLook::from(look)),
            Alpha::Opaque => Material::new(look),
        })
    };
    (0..model.materials.len()).map(one).collect()
}

/// One material of the model for the soft light of `include/soft.wgsl`, whose sun is the fill light of the view.
pub fn soft_material(model: &Model, index: usize, mut images: impl FnMut(&str) -> Result<Texture>) -> Result<Material> {
    let (look, alpha) = look(model, index, &mut images)?;
    Ok(match alpha {
        Alpha::Mask(_) => Material::new(SoftCutLook::from(look)),
        Alpha::Blend => Material::new(SoftBlendLook::from(look)),
        Alpha::Opaque if look.double_sided => Material::new(SoftDoubleLook::from(look)),
        Alpha::Opaque => Material::new(SoftLook::from(look)),
    })
}

/// Everything about a material but its shader.
fn look(model: &Model, i: usize, images: &mut dyn FnMut(&str) -> Result<Texture>) -> Result<(Look, Alpha)> {
    let (material, none) = (&model.materials[i], Finish::default());
    let finish = model.finishes.get(i).unwrap_or(&none);
    let mut image = |path: Option<&String>| path.map_or(Ok(Texture::WHITE), |path| images(path));
    let mut look = Look {
        albedo: material.color,
        metallic: material.metallic,
        roughness: material.roughness,
        double_sided: finish.double_sided,
        unlit: finish.unlit,
        albedo_texture: image(material.image.as_ref())?,
        normal_texture: image(material.normal_map.as_ref().map(|(path, _)| path))?,
        normal_scale: material.normal_map.as_ref().map_or(1., |(_, scale)| *scale),
        normal_enabled: material.normal_map.is_some(),
        metal_texture: image(finish.metallic_roughness_image.as_ref())?,
        occlusion_texture: image(finish.occlusion_image.as_ref().map(|(path, _)| path))?,
        occlusion: finish.occlusion_image.as_ref().map_or(0., |(_, strength)| *strength),
        occlusion_uv2: finish.occlusion_uv2,
        emission_texture: image(finish.emission_image.as_ref())?,
        ..Look::default()
    };
    let shines = material.color.srgb_to_linear();
    let shines = [shines.r, shines.g, shines.b].map(|part| part * material.glow);
    let [r, g, b] = finish.emission.unwrap_or(shines);
    look.emission = Color::new(r, g, b, 1.).linear_to_srgb();
    if let Some(uv) = finish.uv {
        let (sin, cos) = agentengine_core::real::sincosf(uv.rotation);
        let [x, y] = uv.scale;
        look.uv_x = Vec4::new(cos * x, sin * y, uv.offset[0], 0.);
        look.uv_y = Vec4::new(-sin * x, cos * y, uv.offset[1], 0.);
    }
    if let Alpha::Mask(cut) = finish.alpha {
        look.alpha_cut = cut;
    }
    Ok((look, finish.alpha))
}

/// The model as it stands at rest, in one mesh. One material more than the model has is for surfaces without any.
pub fn mesh(model: &Model, materials: &[Material]) -> Result<Mesh> {
    let places = places(model);
    let joints = model.joints();
    let still: Vec<_> = joints.iter().map(|joint| places[joint.node as usize] * joint.inverse_bind).collect();
    let weights: Vec<f32> = model.morphs.iter().flat_map(|m| m.weights.iter().copied()).collect();
    let skin = skin(model, materials)?;
    let figure = skin.figure();
    figure.pose(&still, &weights)?;
    let bent = figure.mesh();
    let surfaces = skin.mesh().surfaces().iter().zip(skin.surfaces()).enumerate();
    let surfaces = surfaces.map(|(i, (surface, bends))| {
        let positions = bent.points(i).into_owned();
        // Of each vertex the joint that it follows most.
        let bone = |k: usize| {
            let (weights, joints) = (bends.weights[k], bends.joints[k]);
            still[usize::from(joints[(0..4).fold(0, |a, b| if weights[b] > weights[a] { b } else { a })])].basis
        };
        let normals = surface.normals.iter().enumerate().map(|(k, normal)| {
            let morphs = weights.iter().zip(&bends.morphs).filter_map(|(w, list)| Some(list.get(k)?.1 * f64::from(*w)));
            let turned = bone(k).inverse().transposed() * morphs.fold(*normal, |a, b| a + b);
            turned.normalized()
        });
        let tangents = surface.tangents.iter().enumerate().map(|(k, t)| {
            let turned = (bone(k) * Vec3::new(t.x, t.y, t.z)).normalized();
            Vec4::new(turned.x, turned.y, turned.z, t.w)
        });
        Surface { positions, normals: normals.collect(), tangents: tangents.collect(), ..surface.clone() }
    });
    Mesh::new(surfaces.collect())
}

/// The model with its bones. A pose has the matrices and weights that `Rig::show` of `agentengine-animation`
/// gives. Meshes that hang on a node without a skin move with that node. The materials are as for [`mesh`].
pub fn skin(model: &Model, materials: &[Material]) -> Result<Skin> {
    skin_with(model, materials, Skinning::Linear, 4, None)
}

/// How to combine the joints of the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Skinning {
    #[default]
    Linear,
    Dual,
    /// Use dual quaternions along a bone and between neighbours, linear blending where bones branch.
    Mixed,
}

/// Redistribute a vertex's weights, given its position and the indices in [`Model::joints`].
pub type Spread<'a> = dyn Fn(Vec3, &mut [u16], &mut [f32]) + 'a;

/// Extra matrices at the end of the model's pose, for example to spread a twist along an arm.
pub struct Palette<'a> {
    /// Total number of matrices, including the model's own.
    pub joints: usize,
    /// Called once per vertex while loading, in the source order of the chosen
    /// four or eight influences, for every blend. Linear uses the edited rows.
    /// Dual and mixed carry edits by binding within each exact source tie.
    /// Distinct permutations of the same bindings can write a common order
    /// by returning the same complete row, including weights. A write can
    /// look exactly like leaving one endpoint untouched. If taking it literally
    /// would split an edge whose binding orders agree, those orders take priority.
    /// Identical rows keep a known winner from before rounding. Copies at a
    /// cutoff share the selected binding's edit at that point when it is unique.
    /// Changing the blend later never calls the callback again.
    pub spread: &'a Spread<'a>,
}

/// As [`skin`], choosing the blend and at most four or eight joints per vertex. A model that has only
/// four keeps its smaller layout. A palette can redistribute weights without changing the model.
pub fn skin_with(
    model: &Model,
    materials: &[Material],
    method: Skinning,
    limit: u8,
    palette: Option<Palette<'_>>,
) -> Result<Skin> {
    if !matches!(limit, 4 | 8) {
        return Err(Fault::new(format!("{limit} joints per vertex")).fix("Choose 4 or 8 joints"));
    }
    let eight = limit == 8 && model.eight_joints;
    let (places, joints) = (places(model), model.joints());
    let count = palette.as_ref().map_or(joints.len(), |p| p.joints);
    if !(joints.len()..=65536).contains(&count) {
        return Err(Fault::new(format!("{count} matrices for a model with {} joints", joints.len()))
            .fix("Include all model joints in the palette and use at most 65536 matrices"));
    }
    let mut surfaces: Vec<Surface> = Vec::new();
    let mut bends: Vec<Bends> = Vec::new();
    let mut alternate = Alternates::new();
    let mut ties = Vec::new();
    let pending = method == Skinning::Linear || palette.is_some();
    let ordered = !pending || method == Skinning::Mixed;
    // Small parts with one material become one surface.
    let mut open: HashMap<Option<u32>, usize> = HashMap::new();
    // Rig and clip weights follow model.morphs, once per mesh even if several nodes show it.
    let mut targets = 0;
    let mut morphs = HashMap::new();
    for morph in &model.morphs {
        morphs.insert(morph.mesh, (targets, morph));
        targets += morph.names.len();
    }
    for (i, node) in model.nodes.iter().enumerate() {
        let Some(mesh) = node.mesh else { continue };
        let (skin, whole) = model.joints_of(i as u32);
        // A mirrored part would show its inside.
        let first = &joints[skin.unwrap_or(whole) as usize];
        let basis = (places[first.node as usize] * first.inverse_bind).basis;
        let mirrored = basis.determinant() < 0.;
        let scale = basis.get_scale().to_array().into_iter().fold(0., |a: f32, b| a.max(b.abs()));
        let morph = morphs.get(&mesh).copied();
        if node.visible {
            for (k, source) in model.meshes[mesh as usize].surfaces.iter().enumerate() {
                let (mut surface, mut own) = part(model, source, materials, (skin, whole, scale), eight, &joints)?;
                if mirrored {
                    mirror(&mut surface);
                }
                let joined = morph.is_none();
                let known = open.get(&source.material).filter(|_| joined).copied();
                if let Some(start) = skin {
                    let (s, base) = known.map_or((surfaces.len(), 0), |s| (s, bends[s].joints.len()));
                    for (i, ids, [_, cutoff]) in model.tied_quartet_groups(source, &joints[start as usize..]) {
                        let global = ids.map(|j| start as usize + usize::from(j));
                        if global.iter().any(|&j| j >= joints.len()) {
                            return Err(Fault::new(format!("Missing joint in a tie at vertex {i} of mesh {mesh}"))
                                .fix("Include all tied joints in the skin of this mesh"));
                        }
                        let mut other = own.row(i);
                        other.joints = global.map(|j| j as u16);
                        if palette.is_some() {
                            ties.push(Ties { at: (s, base + i), cutoff });
                        }
                        if own.joints[i] == other.joints {
                            continue;
                        }
                        // Keep only the rows that differ, so changing the blend later
                        // can recover even a joint that was fifth in the source.
                        if ordered {
                            other.swap(&mut own, i);
                        }
                        alternate.insert((s, base + i), other);
                    }
                }
                if let Some(known) = known {
                    join(&mut surfaces[known], surface);
                    bends[known].joints.extend(own.joints);
                    bends[known].weights.extend(own.weights);
                    bends[known].more.extend(own.more);
                    continue;
                }
                if joined {
                    open.insert(source.material, surfaces.len());
                }
                // Even an unreferenced or hidden mesh has weights in the model's pose.
                own.morphs.resize_with(targets, Vec::new);
                if let Some((first_target, morph)) = morph {
                    for target in 0..morph.names.len() {
                        own.morphs[first_target + target] = model.morph_offsets(morph, k, target);
                    }
                }
                surfaces.push(surface);
                bends.push(own);
            }
        }
    }
    if surfaces.is_empty() {
        return Err(Fault::new("The model shows no mesh").fix("Export at least one visible mesh with it"));
    }
    let mesh = Mesh::new(surfaces)?;
    let mut bindings = binding_slots(&joints);
    if ordered {
        let source = if method == Skinning::Mixed { Seams::Mixed(model, &joints) } else { Seams::Imported };
        if pending {
            // Mixed needs the skeleton before extra matrices are introduced.
            // Keep only its shares. Reconcile the finished rows after the edit.
            let mut copies = Alternates::new();
            reconcile(mesh.surfaces(), &mut bends, &bindings, &mut copies, source);
            for rows in [&mut copies, &mut alternate] {
                for (&(s, i), row) in rows {
                    row.swap(&mut bends[s], i);
                }
            }
        } else {
            reconcile(mesh.surfaces(), &mut bends, &bindings, &mut alternate, source);
        }
    }
    let mut redistributed = Vec::new();
    if let Some(palette) = &palette {
        redistributed = apply_palette(mesh.surfaces(), &mut bends, &mut alternate, &ties, &bindings, palette.spread);
        // Extra matrices have no binding in the model. Each is distinct.
        bindings.extend((bindings.len()..count).map(|i| i as u16));
    }
    let blend = if method == Skinning::Linear { Blend::Linear } else { Blend::Dual };
    let skin = Skin::prepare(mesh, bends, count, Some(redistributed))?;
    if pending {
        Ok(skin.with_alternate(alternate, Some(bindings))?.blend(blend))
    } else {
        skin.blend(blend).with_alternate(alternate, None)
    }
}

struct Ties {
    at: (usize, usize),
    cutoff: Slots,
}

fn apply_palette(
    surfaces: &[Surface],
    bends: &mut [Bends],
    alternate: &mut Alternates,
    ties: &[Ties],
    bindings: &[u16],
    spread: &Spread<'_>,
) -> Vec<Vec<bool>> {
    // Call once in source order, leaving the linear output in place.
    let mut edits = Vec::new();
    for (s, (surface, own)) in surfaces.iter().zip(bends.iter_mut()).enumerate() {
        for (i, &point) in surface.positions.iter().enumerate() {
            let mut before = own.row(i);
            let mut edited = before;
            edited.edit(|j, w| spread(point, j, w));
            if edited != before {
                // Both blends normalize later. Put their source rows on the
                // same scale so only relative edits can move a residual or pivot.
                let weights = edited.slots().1;
                if rescaled(&before.slots().1, &weights) {
                    let scale = |_: &mut [u16], w: &mut [f32]| w.copy_from_slice(&weights[..w.len()]);
                    before.edit(scale);
                    if let Some(ordered) = alternate.get_mut(&(s, i)) {
                        ordered.edit(scale);
                    }
                }
                if edited != before {
                    edits.push(((s, i), before));
                }
                edited.swap(own, i);
            }
        }
    }
    if edits.is_empty() {
        return Vec::new();
    }
    let mut redistributed: Vec<_> = bends.iter().map(|own| vec![false; own.joints.len()]).collect();
    for &((s, i), before) in &edits {
        redistributed[s][i] = changed_winner(before, bends[s].row(i));
    }
    if !alternate.is_empty() {
        let mut choices = Choices::default();
        let row = |(s, i): (usize, usize), before: Influences, ordered: Option<&Influences>| TiedRow {
            before,
            edited: bends[s].row(i),
            ordered: ordered.copied().unwrap_or(before),
            point: point_key(surfaces[s].positions[i]),
            bindings,
        };
        let original = |at: (usize, usize)| {
            edits.binary_search_by_key(&at, |&(key, _)| key).map_or_else(|_| bends[at.0].row(at.1), |n| edits[n].1)
        };
        for tie in ties {
            let sample = row(tie.at, original(tie.at), alternate.get(&tie.at));
            choices.observe(&sample, &tie.cutoff);
        }
        // The copy that supplies a missing binding need not have a tie.
        if !choices.cutoffs.is_empty() {
            for &(at, before) in &edits {
                choices.supply(&row(at, before, alternate.get(&at)));
            }
        }
        let mut written = HashMap::new();
        for tie in ties {
            let Some(other) = alternate.get_mut(&tie.at) else { continue };
            let sample = row(tie.at, original(tie.at), Some(other));
            *other = choices.apply(&sample, &tie.cutoff);
            let (s, i) = tie.at;
            if *other != sample.edited && matches!(choices.orders.get(&sample.written()), Some(Agreement::Different)) {
                written.insert(tie.at, redistributed[s][i]);
            }
            redistributed[s][i] = changed_winner(sample.before, *other);
        }
        keep_edges(surfaces, bends, bindings, alternate, &mut written);
        for ((s, i), changed) in written {
            alternate.remove(&(s, i));
            redistributed[s][i] = changed;
        }
    }
    // Reordered copies share a sum before normalization can round it differently.
    let mut copies = HashMap::new();
    for ((s, i), before) in edits {
        let edited = bends[s].row(i);
        if before.slots().0 != edited.slots().0 {
            let key = binding_weights(edited, bindings);
            if alternate.get(&(s, i)).is_none_or(|&dual| binding_weights(dual, bindings) == key) {
                copies.entry((point_key(surfaces[s].positions[i]), key)).or_insert((s, i));
            }
        }
    }
    if !copies.is_empty() {
        for (s, surface) in surfaces.iter().enumerate() {
            for (i, &point) in surface.positions.iter().enumerate() {
                let key = binding_weights(bends[s].row(i), bindings);
                if let Some(&first) = copies.get(&(point_key(point), key))
                    && first != (s, i)
                {
                    let row = alternate.get(&first).copied().unwrap_or_else(|| bends[first.0].row(first.1));
                    alternate.insert((s, i), row);
                    redistributed[s][i] = redistributed[first.0][first.1];
                }
            }
        }
    }
    alternate.retain(|&(s, i), row| *row != bends[s].row(i));
    if redistributed.iter().flatten().any(|&changed| changed) {
        keep_winners(bends, bindings, alternate, &mut redistributed);
    }
    redistributed
}

// A third point can write exactly one endpoint's source order. Keep a
// shared binding order connected across faces, even when weights vary.
// Disconnected triangles are free to choose different orders.
fn keep_edges(
    surfaces: &[Surface],
    bends: &[Bends],
    bindings: &[u16],
    alternate: &Alternates,
    written: &mut HashMap<(usize, usize), bool>,
) {
    for (s, surface) in surfaces.iter().enumerate() {
        if written.is_empty() {
            return;
        }
        let output = |i| binding_order(bends[s].row(i), bindings);
        let projected = |i| alternate.get(&(s, i)).map_or_else(|| output(i), |&r| binding_order(r, bindings));
        let candidate = |i| written.contains_key(&(s, i)).then(|| output(i));
        let mut linked = HashMap::<usize, Vec<usize>>::new();
        let mut keep = Vec::new();
        for face in surface.indices.as_chunks::<3>().0 {
            let [a, b, c] = face.map(|v| v as usize);
            for (i, j) in [(a, b), (b, c), (c, a)] {
                let (a, b) = (candidate(i), candidate(j));
                if a.is_none() && b.is_none() {
                    continue;
                }
                let order = projected(i);
                if order != projected(j) {
                    continue;
                }
                let (a, b) = (a.unwrap_or(order), b.unwrap_or(order));
                if a != b {
                    keep.extend([i, j]);
                } else if a != order {
                    linked.entry(i).or_default().push(j);
                    linked.entry(j).or_default().push(i);
                }
            }
        }
        while let Some(i) = keep.pop() {
            if written.remove(&(s, i)).is_some()
                && let Some(more) = linked.remove(&i)
            {
                keep.extend(more);
            }
        }
    }
}

// Even a unique source winner can round below another joint. A callback
// copying that cooked row must keep its pivot, whether or not the source tied.
fn keep_winners(bends: &[Bends], bindings: &[u16], alternate: &Alternates, redistributed: &mut [Vec<bool>]) {
    let dual = |(s, i)| alternate.get(&(s, i)).copied().unwrap_or_else(|| bends[s].row(i));
    let mut first = HashSet::new();
    for (s, flags) in redistributed.iter().enumerate() {
        for (i, &changed) in flags.iter().enumerate() {
            if changed {
                continue;
            }
            let row = dual((s, i));
            let (_, w) = row.slots();
            if w[1..].iter().any(|&v| v > w[0]) {
                first.insert(binding_parts::<8>(row, bindings));
            }
        }
    }
    if first.is_empty() {
        return;
    }
    for (s, flags) in redistributed.iter_mut().enumerate() {
        for (i, changed) in flags.iter_mut().enumerate() {
            if *changed && first.contains(&binding_parts(dual((s, i)), bindings)) {
                *changed = false;
            }
        }
    }
}

type Part = (u16, u32);
type Contributions = [Part; 8];
type Seam = ([u32; 3], Contributions);
type BindingOrder = [Option<u16>; 8];
type Slots = std::ops::Range<u8>;

struct TiedRow<'a> {
    before: Influences,
    edited: Influences,
    ordered: Influences,
    point: [u32; 3],
    bindings: &'a [u16],
}

fn binding_order(row: Influences, bindings: &[u16]) -> BindingOrder {
    binding_parts(row, bindings).map(|(id, w)| (w != 0).then_some(id))
}

impl TiedRow<'_> {
    fn written(&self) -> (BindingOrder, Contributions) {
        let mut source = binding_order(self.ordered, self.bindings);
        source.sort_unstable();
        (source, binding_parts(self.edited, self.bindings))
    }

    fn seam(&self) -> Seam {
        (self.point, binding_weights(self.ordered, self.bindings))
    }

    fn missing(&self, cut: &Slots) -> impl Iterator<Item = usize> {
        cut.clone()
            .map(usize::from)
            .filter(move |&k| !cut.clone().any(|b| self.before.joints[usize::from(b)] == self.ordered.joints[k]))
    }
}

#[derive(Default)]
enum Agreement<T> {
    #[default]
    Empty,
    Same(T),
    Different,
}

impl<T: Eq> Agreement<T> {
    fn include(&mut self, value: T) {
        match self {
            Self::Empty => *self = Self::Same(value),
            Self::Same(first) if *first != value => *self = Self::Different,
            _ => {}
        }
    }
}

#[derive(Default)]
struct Choices {
    // Distinct input permutations can write a single complete order.
    // Source weights may differ. Every written binding and amount must agree.
    orders: HashMap<(BindingOrder, Contributions), Agreement<BindingOrder>>,
    // Copies at the same point can present equal contributions in any order.
    cutoffs: HashMap<(Seam, Part), Agreement<Part>>,
}

impl Choices {
    fn observe(&mut self, row: &TiedRow<'_>, cutoff: &Slots) {
        self.orders.entry(row.written()).or_default().include(binding_order(row.before, row.bindings));
        for k in row.missing(cutoff) {
            let selected = binding_parts::<4>(row.ordered, row.bindings)[k];
            self.cutoffs.entry((row.seam(), selected)).or_default();
        }
    }

    fn supply(&mut self, row: &TiedRow<'_>) {
        let seam = row.seam();
        let projected = ordered_edit(row.before, row.edited, row.ordered.joints);
        let source = binding_parts::<4>(row.ordered, row.bindings);
        let edited = binding_parts::<4>(projected, row.bindings);
        for k in 0..4 {
            if source[k] != edited[k]
                && row.before.joints.contains(&row.ordered.joints[k])
                && let Some(request) = self.cutoffs.get_mut(&(seam, source[k]))
            {
                request.include(edited[k]);
            }
        }
    }

    fn apply(&self, row: &TiedRow<'_>, cutoff: &Slots) -> Influences {
        let mut dual = ordered_edit(row.before, row.edited, row.ordered.joints);
        if !cutoff.is_empty() {
            dual.edit(|j, w| {
                for k in row.missing(cutoff) {
                    // An edit to a discarded joint cannot take the place of
                    // the selected joint, even if its supplier is ambiguous.
                    let selected = binding_parts::<4>(row.ordered, row.bindings)[k];
                    (j[k], w[k]) = match self.cutoffs.get(&(row.seam(), selected)) {
                        Some(&Agreement::Same((id, amount))) => (id, f32::from_bits(amount)),
                        _ => (row.ordered.joints[k], row.ordered.slots().1[k]),
                    };
                }
            });
        }
        dual
    }
}

fn rescaled(old: &[f32; 8], new: &[f32; 8]) -> bool {
    if new[0] == old[0] || new[0] <= 0. || old[0] <= 0. {
        return false;
    }
    // Dividing two rounded values can miss the original multiplier by
    // one float. Require it to reproduce every weight exactly.
    let scale = new[0] / old[0];
    [scale, scale.next_down(), scale.next_up()]
        .into_iter()
        .any(|s| s > 0. && s.is_finite() && old.iter().zip(new).all(|(&a, &b)| a * s == b))
}

// Keep the winner chosen before rounding if an edit cannot overtake it.
fn changed_winner(before: Influences, after: Influences) -> bool {
    let (_, old) = before.slots();
    let (_, new) = after.slots();
    new[0] < old[0] || old[1..].iter().zip(&new[1..]).any(|(&a, &b)| b > a && b >= new[0])
}

fn point_key(point: Vec3) -> [u32; 3] {
    point.to_array().map(|v| if v == 0. { 0 } else { v.to_bits() })
}

// Compare the callback's finished contributions before normalization. Two
// palettes can use different numbers and slots for exactly the same binding.
fn binding_parts<const N: usize>(row: Influences, bindings: &[u16]) -> [(u16, u32); N] {
    let (j, w) = row.slots();
    std::array::from_fn(|i| {
        if w[i] > 0. { (bindings.get(usize::from(j[i])).copied().unwrap_or(j[i]), w[i].to_bits()) } else { (0, 0) }
    })
}

fn binding_weights(row: Influences, bindings: &[u16]) -> [(u16, u32); 8] {
    let mut parts = binding_parts(row, bindings);
    parts.sort_unstable();
    parts
}

/// Carry edits by the original joint of an exact tie. The cooker's rounding
/// residual belongs to its slot, so only an explicitly changed amount moves.
fn ordered_edit(before: Influences, edited: Influences, ordered: [u16; 4]) -> Influences {
    let (_, weights) = before.slots();
    let (_, values) = edited.slots();
    // Only the source records which slots tied. An edited ID can belong
    // to a completely different weight group, so never match on it.
    let mut from = [0, 1, 2, 3];
    for i in 0..4 {
        let open = |k: usize| weights[k] > 0. && before.joints[from[k]] != ordered[k];
        if open(i)
            && let Some(k) = (0..4).find(|&k| open(k) && before.joints[from[k]] == ordered[i])
        {
            from.swap(i, k);
        }
    }
    let mut row = edited;
    row.edit(|j, w| {
        for (i, k) in from.into_iter().enumerate() {
            let old = before.joints[k];
            // An unchanged fourth-place tie can introduce a joint outside this quartet.
            j[i] = if old != ordered[i] && old == edited.joints[k] && values[k] == weights[k] {
                ordered[i]
            } else {
                edited.joints[k]
            };
            w[i] = if values[k] == weights[k] { weights[i] } else { values[k] };
        }
    });
    row
}

/// A cooked quartet gives its rounding error to the first joint. Equal weights can then
/// differ by two units, or three after the second quartet has taken its share. Keep the
/// exact set of weights but ignore the order of the joints within such a tie.
fn seam_key(own: &Bends, i: usize, bindings: &[u16], prepared: bool) -> ([u32; 8], [u16; 8]) {
    let mut parts = [(0, 0.); 8];
    for (part, (j, w)) in parts.iter_mut().zip(own.parts(i)) {
        *part = (bindings[usize::from(j)], w);
    }
    // The deferred pass sees the weights after Skin::prepare. Use the same
    // normalization, in slot order, before comparing newly imported rows.
    if !prepared {
        let sum: f32 = parts.iter().map(|(_, w)| w).sum();
        if sum > 0. && sum != 1. {
            for (_, w) in &mut parts {
                *w /= sum;
            }
        }
    }
    parts.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
    let weights = parts.map(|(_, w)| w);
    let mut joints = parts.map(|(j, _)| j);
    let margin = if own.more.is_empty() { 2. } else { 3. } / 65535. + f32::EPSILON;
    let mut start = 0;
    while start < weights.len() && weights[start] > 0. {
        let end = start + weights[start..].partition_point(|&w| w > 0. && weights[start] - w <= margin);
        joints[start..end].sort_unstable();
        start = end;
    }
    (weights.map(f32::to_bits), joints)
}

fn binding_slots(joints: &[Joint]) -> Vec<u16> {
    // Two skins may number the same bindings differently. Keep the seam key small
    // by naming each distinct binding with its first slot in the model.
    let mut slots = HashMap::new();
    joints.iter().enumerate().map(|(i, j)| *slots.entry(j.binding()).or_insert(i as u16)).collect()
}

pub(crate) enum Seams<'a> {
    Imported,
    Mixed(&'a Model, &'a [Joint]),
    Prepared(Option<&'a mut [Vec<bool>]>),
}

/// Copies at a normal, UV or material split need identical weights and the same hemisphere
/// pivot, even with pure dual blending. Only a mixed skin needs the graph of neighbouring vertices.
pub(crate) fn reconcile(
    surfaces: &[Surface],
    bends: &mut [Bends],
    bindings: &[u16],
    alternate: &mut Alternates,
    source: Seams<'_>,
) {
    let prepared = matches!(source, Seams::Prepared(_));
    let (mixed, mut changed) = match source {
        Seams::Mixed(model, joints) => (Some((model, joints)), None),
        Seams::Prepared(changed) => (None, changed),
        Seams::Imported => (None, None),
    };
    let mut known = HashMap::new();
    let mut vertices = Vec::new();
    let mut share: Vec<f32> = Vec::new();
    let mut edges = Vec::new();
    for (s, surface) in surfaces.iter().enumerate() {
        let at = vertices.len();
        for (i, p) in surface.positions.iter().enumerate() {
            let own = &bends[s];
            let point = point_key(*p);
            let next = known.len();
            let (id, first, k) = *known.entry((point, seam_key(own, i, bindings, prepared))).or_insert((next, s, i));
            if (first, k) != (s, i) {
                // Copies must agree on whether to compare the rounded weights
                // again, even if the callback reached this row in different ways.
                if let Some(changed) = changed.as_deref_mut() {
                    changed[s][i] = changed[first][k];
                }
                let mut row = bends[first].row(k);
                if row != own.row(i) {
                    row.swap(&mut bends[s], i);
                    // A tie may already have saved the original linear row.
                    alternate.entry((s, i)).or_insert(row);
                }
            } else if let Some((model, joints)) = mixed {
                let adjacent = |a: u32, b: u32| {
                    a == b || model.nodes[a as usize].parent == Some(b) || model.nodes[b as usize].parent == Some(a)
                };
                let bones = own.parts(i).map(|(joint, _)| joints[usize::from(joint)].node);
                let together = bones.clone().all(|a| bones.clone().all(|b| adjacent(a, b)));
                share.push(f32::from(together));
            }
            if mixed.is_some() {
                vertices.push(id);
            }
        }
        if mixed.is_none() {
            continue;
        }
        for face in surface.indices.as_chunks::<3>().0 {
            let [a, b, c] = face.map(|v| vertices[at + v as usize]);
            for (a, b) in [(a, b), (b, c), (c, a)] {
                if a != b {
                    edges.push((a.min(b), a.max(b)));
                }
            }
        }
    }
    alternate.retain(|&(s, i), row| *row != bends[s].row(i));
    if mixed.is_none() {
        return;
    }
    // A branch must stay linear. Feather its boundary outwards, counting each neighbour once.
    edges.sort_unstable();
    edges.dedup();
    let mut count = vec![1_f32; share.len()];
    for &(a, b) in &edges {
        count[a] += 1.;
        count[b] += 1.;
    }
    for _ in 0..3 {
        let mut sum = share.clone();
        for &(a, b) in &edges {
            sum[a] += share[b];
            sum[b] += share[a];
        }
        for ((s, total), n) in share.iter_mut().zip(sum).zip(&count) {
            *s = s.min(total / n);
        }
    }
    let mut bytes = vertices.into_iter().map(|id| (share[id] * 255.).round() as u8);
    for own in bends {
        own.dual = bytes.by_ref().take(own.joints.len()).collect();
    }
}

fn part(
    model: &Model,
    source: &agentengine_assets::Surface,
    materials: &[Material],
    (skin, whole, scale): (Option<u32>, u32, f32),
    eight: bool,
    palette: &[Joint],
) -> Result<(Surface, Bends)> {
    let count = source.vertices as usize;
    let wide = |joint: u32| u16::try_from(joint).map_err(|_| Fault::new("A model can have at most 65536 joints"));
    let whole = ([wide(whole)?, 0, 0, 0], [1., 0., 0., 0.]);
    let mut bends = Bends { joints: vec![whole.0; count], weights: vec![whole.1; count], ..Bends::default() };
    if eight {
        bends.more.resize(count, Default::default());
        if let Some(skin) = skin {
            let rows = model.influences8_for(source, &palette[skin as usize..]);
            for (i, (joints, weights)) in rows.into_iter().enumerate() {
                if weights.iter().any(|weight| *weight > 0.) {
                    let mut global = [0; 8];
                    for (own, joint) in global.iter_mut().zip(joints) {
                        *own = wide(skin + u32::from(joint))?;
                    }
                    [bends.joints[i], bends.more[i].0] = bytemuck::cast(global);
                    [bends.weights[i], bends.more[i].1] = bytemuck::cast(weights);
                }
            }
        }
    } else if let Some(skin) = skin {
        for (i, (joints, weights)) in model.influences(source).into_iter().enumerate() {
            if weights.iter().any(|weight| *weight > 0.) {
                for (own, joint) in bends.joints[i].iter_mut().zip(joints) {
                    *own = wide(skin + u32::from(joint))?;
                }
                bends.weights[i] = weights;
            }
        }
    }
    let bumpy = source.material.is_some_and(|m| model.materials[m as usize].normal_map.is_some());
    let mut lods: Vec<Lod> = Vec::new();
    for lod in source.lods.iter().filter(|lod| lod.indices > 0) {
        // No point of it is further off than one pixel.
        let pixels = 1. / (lod.edge * scale).max(1e-6);
        if lods.last().is_none_or(|last| pixels < last.pixels) {
            lods.push(Lod { pixels, indices: model.corners(lod.first_index, lod.indices) });
        }
    }
    let surface = Surface {
        positions: model.points(source),
        normals: model.directions(source),
        tangents: if bumpy { model.tangents_of(source).into_iter().map(Vec4::from).collect() } else { Vec::new() },
        colors: model.colors(source).iter().map(|c| Color::from(c.map(|v| f32::from(v) / 255.))).collect(),
        uv: model.uvs(source),
        uv2: model.uvs2(source),
        indices: model.corners(source.first_index, source.indices),
        lods,
        material: Some(match source.material {
            Some(i) => materials.get(i as usize).cloned().ok_or_else(|| {
                Fault::new(format!("{} materials for a model with {}", materials.len(), model.materials.len()))
                    .fix("Pass what `models::materials` gave")
            })?,
            None => materials.get(model.materials.len()).cloned().unwrap_or_else(|| Material::new(Look::default())),
        }),
        ..Surface::default()
    };
    Ok((surface, bends))
}

/// Read a range of pieces at original resolution for a CPU query. Merely
/// drawing the mesh never needs these expanded vertices or coarser copies.
pub fn page_surface(mesh: &Mesh) -> Result<Surface> {
    let pages =
        mesh.pages().ok_or_else(|| Fault::new("This mesh has no geometry pages").fix("Read its surfaces directly"))?;
    let mut surface = Surface::default();
    for info in &pages.pages {
        let page = info.load(&pages.assets, &pages.file)?;
        let model = &page.streams;
        let all = agentengine_assets::Surface {
            bounds: info.bounds,
            material: None,
            first_vertex: 0,
            vertices: info.vertices,
            first_index: 0,
            indices: info.indices,
            lods: Vec::new(),
        };
        let base = surface.positions.len() as u32;
        surface.positions.extend(model.points(&all));
        surface.normals.extend(model.directions(&all));
        if !model.tangents().is_empty() {
            surface.tangents.extend(model.tangents_of(&all).into_iter().map(Vec4::from));
        }
        surface.colors.extend(model.colors(&all).into_iter().map(|c| Color::from(c.map(|v| f32::from(v) / 255.))));
        surface.uv.extend(model.uvs(&all));
        surface.uv2.extend(model.uvs2(&all));
        for piece in &page.pieces {
            let level = &piece.levels[0];
            surface.indices.extend(model.corners(level.first_index, level.indices).into_iter().map(|i| base + i));
        }
    }
    Ok(surface)
}

/// Turn all triangles around.
fn mirror(surface: &mut Surface) {
    let lists = surface.lods.iter_mut().map(|lod| &mut lod.indices).chain([&mut surface.indices]);
    for face in lists.flat_map(|list| list.as_chunks_mut::<3>().0) {
        face.swap(1, 2);
    }
    surface.tangents.iter_mut().for_each(|tangent| tangent.w = -tangent.w);
}

fn join(into: &mut Surface, more: Surface) {
    let first = into.positions.len() as u32;
    // Each level holds the level of both that is as coarse. One without so many stays as it is.
    let mut lods: Vec<Lod> = Vec::new();
    for i in 0..into.lods.len().max(more.lods.len()) {
        let of = |surface: &Surface| match surface.lods.get(i).or(surface.lods.last()) {
            Some(lod) => (lod.pixels, lod.indices.clone()),
            None => (f32::INFINITY, surface.indices.clone()),
        };
        let ((a, mut indices), (b, others)) = (of(into), of(&more));
        indices.extend(others.iter().map(|i| first + i));
        let pixels = a.min(b);
        if lods.last().is_some_and(|last| last.pixels <= pixels) {
            lods.pop();
        }
        lods.push(Lod { pixels, indices });
    }
    into.lods = lods;
    into.positions.extend(more.positions);
    into.normals.extend(more.normals);
    into.tangents.extend(more.tangents);
    into.colors.extend(more.colors);
    into.uv.extend(more.uv);
    into.uv2.extend(more.uv2);
    into.indices.extend(more.indices.iter().map(|i| first + i));
}

/// Where the nodes are at rest, in the space of the model.
fn places(model: &Model) -> Vec<Transform3D> {
    let mut places: Vec<Transform3D> = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        let above = node.parent.map_or(Transform3D::IDENTITY, |parent| places[parent as usize]);
        places.push(above * node.transform);
    }
    places
}

/// The lamps of a model with their places in it. The number is that of the node, for lamps on moving parts. A
/// sun belongs to the [`crate::Environment`] and is left out.
pub fn lights(model: &Model) -> Vec<(usize, Transform3D, Light)> {
    let places = places(model);
    let lamp = |light: &agentengine_assets::Light| {
        let spot = match light.kind {
            LightKind::Directional => return None,
            LightKind::Point => None,
            LightKind::Spot(_, outer) => Some(Spot { shadow: false, angle: outer.to_degrees(), attenuation: 1. }),
        };
        // Without a range it goes as far as it is brighter than a hundredth.
        let range = light.range.unwrap_or_else(|| (light.intensity * 100.).sqrt()).clamp(0.1, 1000.);
        let [r, g, b] = light.color;
        let color = Color::new(r, g, b, 1.).linear_to_srgb();
        let light_ =
            Light { color, energy: light.intensity, range: range.into(), attenuation: 2., spot, ..Light::default() };
        Some((light.node as usize, places[light.node as usize], light_))
    };
    model.lights.iter().filter_map(lamp).collect()
}

#[cfg(doctest)]
#[doc = include_str!("../Figures.md")]
struct Figures;

#[test]
fn skin_morphs_follow_the_mesh_order_even_for_repeated_nodes() -> Result<()> {
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":1},{"mesh":0},{"mesh":1}],
        "meshes":[
            {"weights":[0.25],"primitives":[{"attributes":{"POSITION":0},"targets":[{"POSITION":1}]}]},
            {"weights":[0.5],"primitives":[{"attributes":{"POSITION":0},"targets":[{"POSITION":1}]}]}],
        "buffers":[{"uri":"points.bin","byteLength":72}],
        "bufferViews":[{"buffer":0,"byteLength":72}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5126,"type":"VEC3","byteOffset":36,"count":3}]
    }"#;
    let points = [Vec3::ZERO, Vec3::UP, Vec3::BACK, Vec3::RIGHT, Vec3::RIGHT, Vec3::RIGHT];
    let bytes: Vec<_> = points.into_iter().flat_map(Vec3::to_array).flat_map(f32::to_le_bytes).collect();
    let model = agentengine_assets::read_gltf("pair.gltf", text, |_| Some(bytes.clone()))?.model;
    let suit = skin(&model, &[])?;
    assert_eq!(suit.targets(), 2);
    let figure = suit.figure();
    figure.pose(&[Transform3D::IDENTITY; 3], &[1., 2.])?;
    let rest = mesh(&model, &[])?;
    for (i, x) in [2., 1., 2.].into_iter().enumerate() {
        assert!(figure.mesh().points(i).iter().all(|p| p.x == x));
        assert!(rest.points(i).iter().all(|p| p.x == x / 4.));
    }
    Ok(())
}

#[test]
fn skin_keeps_the_morph_slots_of_an_unreferenced_mesh() -> Result<()> {
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0}],
        "meshes":[
            {"primitives":[{"attributes":{"POSITION":0}}]},
            {"weights":[0.5],"primitives":[{"attributes":{"POSITION":0},"targets":[{"POSITION":0}]}]}],
        "buffers":[{"uri":"points.bin","byteLength":36}],
        "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"type":"VEC3","count":3}]
    }"#;
    let points = [Vec3::ZERO, Vec3::UP, Vec3::BACK];
    let bytes: Vec<_> = points.into_iter().flat_map(Vec3::to_array).flat_map(f32::to_le_bytes).collect();
    let mut model = agentengine_assets::read_gltf("pair.gltf", text, |_| Some(bytes.clone()))?.model;
    for hidden in [false, true] {
        if hidden {
            model.nodes.push(agentengine_assets::Node { mesh: Some(1), visible: false, ..model.nodes[0].clone() });
        }
        let rest = mesh(&model, &[])?;
        let suit = skin(&model, &[])?;
        assert_eq!(suit.targets(), 1);
        let figure = suit.figure();
        figure.pose(&vec![Transform3D::IDENTITY; suit.joints()], &[1.])?;
        assert_eq!(rest.points(0), suit.mesh().points(0));
        assert_eq!(figure.mesh().points(0), rest.points(0));
    }
    Ok(())
}

#[test]
fn skin_uses_eight_weights_and_redistributes_them_after_choosing_the_blend() -> Result<()> {
    use std::cell::Cell;
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":1},{},{},{},{},{},{},{},{}],
        "skins":[{"joints":[1]},{"joints":[1,2,3,4,5,6,7,8]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}},
            {"attributes":{"POSITION":0}}]}],
        "buffers":[{"uri":"points.bin","byteLength":84}],
        "bufferViews":[{"buffer":0,"byteLength":84,"byteStride":28}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":3,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":3,"normalized":true}]
    }"#;
    let mut bytes = Vec::new();
    for p in [Vec3::ZERO, Vec3::UP, Vec3::BACK] {
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([0, 1, 2, 3, 40, 40, 40, 40, 4, 5, 6, 7, 25, 25, 25, 20]);
    }
    let model = agentengine_assets::read_gltf("joints.gltf", text, |_| Some(bytes.clone()))?.model;
    let four = skin(&model, &[])?;
    assert!(four.surfaces()[0].more.is_empty());
    assert!(skin_with(&model, &[], Skinning::Linear, 6, None).is_err());
    let extra = four.joints();
    let calls = Cell::new(0);
    let spread = |_: Vec3, joints: &mut [u16], weights: &mut [f32]| {
        assert_eq!((joints.len(), weights.len()), (8, 8));
        if calls.get() < 3 {
            assert_eq!(joints, &[1, 2, 3, 4, 5, 6, 7, 8]);
            assert!((weights[7] - 20. / 255.).abs() < 0.0001);
        }
        joints.fill(extra as u16);
        calls.set(calls.get() + 1);
    };
    let palette = Palette { joints: extra + 1, spread: &spread };
    let suit = skin_with(&model, &[], Skinning::Mixed, 8, Some(palette))?;
    assert_eq!(calls.get(), 6);
    assert_eq!(suit.surfaces()[0].dual, [0, 0, 0, 255, 255, 255]);
    assert_eq!(suit.surfaces()[0].more.len(), 6);
    let mut pose = vec![Transform3D::IDENTITY; extra + 1];
    pose[extra].origin = Vec3::RIGHT;
    let figure = suit.figure();
    figure.pose(&pose, &[])?;
    assert!(figure.mesh().points(0).iter().all(|p| (p.x - 1.).abs() < 1e-5));
    Ok(())
}

#[test]
fn skin_keeps_a_stronger_fourth_joint_even_one_unit_above_the_fifth() -> Result<()> {
    let text = r#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{}],
        "skins":[{"joints":[1,2,3,4,5]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}}]}],
        "buffers":[{"uri":"points.bin","byteLength":108}],
        "bufferViews":[{"buffer":0,"byteLength":108,"byteStride":36}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5123,"type":"VEC4","byteOffset":16,"count":3,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":3},
            {"bufferView":0,"componentType":5123,"type":"VEC4","byteOffset":28,"count":3,"normalized":true}]
    }"#;
    let mut bytes = Vec::new();
    for p in [Vec3::ZERO, Vec3::UP, Vec3::BACK] {
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([0, 1, 2, 4]);
        bytes.extend([20000, 16000, 12000, 8768].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend([3, 0, 0, 0]);
        bytes.extend([8767, 0, 0, 0].into_iter().flat_map(u16::to_le_bytes));
    }
    let read = |source: &str| agentengine_assets::read_gltf("close.gltf", source.as_bytes(), |_| Some(bytes.clone()));
    let model = read(text)?.model;
    let plain = read(&text.replace(",\"JOINTS_1\":3,\"WEIGHTS_1\":4", ""))?.model;
    assert_eq!(model.influence_data(), plain.influence_data());
    let mut pose = vec![Transform3D::IDENTITY; model.joints().len()];
    pose[4].origin = Vec3::RIGHT;
    for method in [Skinning::Linear, Skinning::Dual, Skinning::Mixed] {
        let suit = skin_with(&model, &[], method, 4, None)?;
        assert_eq!(suit.surfaces()[0].joints, [[0, 1, 2, 4]; 3]);
        let figure = suit.figure();
        figure.pose(&pose, &[])?;
        let mesh = figure.mesh();
        let points = mesh.points(0);
        eprintln!("{method:?} fourth joint moved the corner by {} mm", points[0].x * 1000.);
        for point in points.iter() {
            assert!((point.x - 8768. / 56768.).abs() < 2. / 65535., "{point:?}");
        }
    }
    Ok(())
}

#[cfg(test)]
fn cutoff_triangles(reverse: bool) -> Result<Model> {
    weighted_cutoff(reverse, [0, 1, 2], [110, 80, 45, 10])
}

#[cfg(test)]
fn weighted_cutoff(reverse: bool, ids: [u8; 3], weights: [u8; 4]) -> Result<Model> {
    let [a, b, c] = ids;
    cutoff_copies(reverse, [[a, b, c, 3], [a, b, c, 4]], weights, true)
}

#[cfg(test)]
fn cutoff_copies(reverse: bool, ids: [[u8; 4]; 2], weights: [u8; 4], both_tied: bool) -> Result<Model> {
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{}],
        "skins":[{"joints":[1,2,3,4,5]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}}]}],
        "buffers":[{"uri":"points.bin","byteLength":168}],
        "bufferViews":[{"buffer":0,"byteLength":168,"byteStride":28}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":6,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":6,"normalized":true}]
    }"#;
    let mut bytes = Vec::new();
    let mut copies = [(0, 4, Vec3::RIGHT), (1, 3, Vec3::LEFT)];
    if reverse {
        copies.reverse();
    }
    for (i, b, side) in copies {
        for p in [Vec3::UP, Vec3::ZERO, side] {
            bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
            bytes.extend(ids[i]);
            bytes.extend(weights);
            let fifth = if both_tied || i == 1 { weights[3] } else { 0 };
            bytes.extend([b, 0, 0, 0, fifth, 0, 0, 0]);
        }
    }
    Ok(agentengine_assets::read_gltf("cutoff.gltf", text, |_| Some(bytes.clone()))?.model)
}

#[test]
fn skin_breaks_a_tie_at_the_fourth_joint_only_for_opted_in_blends() -> Result<()> {
    let model = cutoff_triangles(false)?;
    let plain = skin(&model, &[])?;
    let mut pose = vec![Transform3D::IDENTITY; plain.joints()];
    pose[3].origin = Vec3::RIGHT;
    let split = |suit: &Skin| -> Result<[f32; 2]> {
        let figure = suit.figure();
        figure.pose(&pose, &[])?;
        let mesh = figure.mesh();
        let moved = mesh.points(0);
        let mut copies = suit.mesh().surfaces()[0]
            .positions
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| (p == Vec3::UP).then_some(moved[i].x));
        Ok([(); 2].map(|_| copies.next().unwrap()))
    };
    let [a, b] = split(&plain)?;
    assert!(((a - b).abs() - 10. / 245.).abs() < 1. / 65535.);
    let original = &plain.surfaces()[0];
    assert!(original.joints.contains(&[0, 1, 2, 3]) && original.joints.contains(&[0, 1, 2, 4]));
    for method in [Skinning::Dual, Skinning::Mixed] {
        let four = skin_with(&model, &[], method, 4, None)?;
        let own = &four.surfaces()[0];
        assert!(own.more.is_empty());
        assert!(own.joints.iter().all(|&j| j == [0, 1, 2, 3]));
        assert_eq!(own.weights, original.weights);
        let [a, b] = split(&four)?;
        assert_eq!(a, b);
        let [a, b] = split(&skin_with(&model, &[], method, 8, None)?)?;
        assert_eq!(a, b);
        assert!((a - 10. / 255.).abs() < 2. / 65535.);
    }

    // A second copy of the mesh has its own palette. Slot three now means the other bone.
    let mut model = model;
    let mut other = model.skins[0].clone();
    other.nodes = vec![model.nodes.len() as u32];
    other.joints.swap(3, 4);
    other.inverse_binds.swap(3, 4);
    other.inverse_binds[0].origin.x = -0.;
    model.nodes.push(model.nodes[0].clone());
    model.skins.push(other);
    let pose: Vec<_> = model
        .joints()
        .iter()
        .map(|joint| {
            let origin = if joint.node == 4 { Vec3::RIGHT } else { Vec3::ZERO };
            Transform3D { origin, ..Transform3D::IDENTITY }
        })
        .collect();
    let points = |skin: &Skin| -> Result<_> {
        let figure = skin.figure();
        figure.pose(&pose, &[])?;
        Ok(figure.mesh().points(0).to_vec())
    };
    let linear = points(&skin(&model, &[])?)?;
    assert!(((linear[0].x - linear[6].x).abs() - 10. / 245.).abs() < 1. / 65535.);
    for method in [Skinning::Dual, Skinning::Mixed] {
        for limit in [4, 8] {
            let suit = skin_with(&model, &[], method, limit, None)?;
            let own = &suit.surfaces()[0];
            assert_eq!(own.joints[..6], own.joints[6..]);
            let moved = points(&suit)?;
            assert_eq!(moved[..6], moved[6..]);
            assert!((moved[0].x - 10. / if limit == 4 { 245. } else { 255. }).abs() < 2. / 65535.);
        }
    }
    // The same bone with a different inverse bind must keep its own matrix.
    model.skins[1].inverse_binds[4].origin.x = 0.25;
    let different = skin_with(&model, &[], Skinning::Dual, 4, None)?;
    assert_eq!(different.surfaces()[0].joints[6][3], 9);
    Ok(())
}

#[test]
fn skin_uses_the_same_eighth_bone_on_both_sides_of_a_split_and_in_both_skins() -> Result<()> {
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{},{},{},{},{},{"mesh":0,"skin":1}],
        "skins":[{"joints":[1,2,3,4,5,6,7,8,9]},{"joints":[1,2,3,4,5,6,7,9,8]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,
            "JOINTS_1":3,"WEIGHTS_1":4,"JOINTS_2":5,"WEIGHTS_2":6}}]}],
        "buffers":[{"uri":"points.bin","byteLength":216}],
        "bufferViews":[{"buffer":0,"byteLength":216,"byteStride":36}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":6,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":24,"count":6,"normalized":true},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":28,"count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":32,"count":6,"normalized":true}]
    }"#;
    let mut data = Vec::new();
    for (a, b, side) in [(7, 8, Vec3::LEFT), (8, 7, Vec3::RIGHT)] {
        for point in [Vec3::UP, Vec3::ZERO, side] {
            data.extend(point.to_array().into_iter().flat_map(f32::to_le_bytes));
            data.extend([0, 1, 2, 3, 31, 31, 31, 31, 4, 5, 6, a, 31, 31, 31, 19, b, 0, 0, 0, 19, 0, 0, 0]);
        }
    }
    let model = agentengine_assets::read_gltf("split.gltf", text, |_| Some(data.clone()))?.model;
    let mut pose = vec![Transform3D::IDENTITY; model.joints().len()];
    for i in [7, 17] {
        pose[i].origin = Vec3::RIGHT;
    }
    for method in [Skinning::Linear, Skinning::Dual, Skinning::Mixed] {
        let suit = skin_with(&model, &[], method, 8, None)?;
        let figure = suit.figure();
        figure.pose(&pose, &[])?;
        let mesh = figure.mesh();
        let points = mesh.points(0);
        assert!((points[0].x - 19. / 236.).abs() < 2. / 65535.);
        for i in [3, 6, 9] {
            assert_eq!(points[i], points[0]);
        }
    }
    // The two palettes put the eighth binding in different slots. Only
    // the selected eight are visible, even to a partial replacement.
    let joints = model.joints();
    let extra = joints.len() as u16;
    for target in [4, 5, 8, 9] {
        let edit = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
            for (id, amount) in j.iter_mut().zip(w) {
                if joints[usize::from(*id)].node == target {
                    *id = extra;
                    *amount *= 0.5;
                }
            }
        };
        let dual = ordered_palette(&model, 8, &edit)?;
        let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
        pose[usize::from(extra)].origin = Vec3::RIGHT;
        assert_eq!(seam_gap(&dual, &pose)?, 0.);
        for i in 0..12 {
            let (ids, _) = dual.surfaces()[0].row(i).slots();
            let nodes = ids.map(|id| if id == extra { 0 } else { joints[usize::from(id)].node });
            assert_eq!(nodes, [1, 2, 3, 4, 5, 6, 7, 8].map(|id| if id == target { 0 } else { id }));
        }
    }
    // All nine now tie. The lowest binding was discarded by the original
    // four-joint stream, and must disappear again when switching back.
    for row in data.chunks_exact_mut(36) {
        row[12..].copy_from_slice(&[8, 7, 6, 5, 28, 28, 28, 28, 4, 3, 2, 1, 28, 28, 28, 28, 0, 0, 0, 0, 28, 0, 0, 0]);
    }
    let tied = agentengine_assets::read_gltf("split.gltf", text, |_| Some(data.clone()))?.model;
    let linear = skin(&tied, &[])?;
    let dual = linear.clone().blend(Blend::Dual);
    let direct = skin_with(&tied, &[], Skinning::Dual, 4, None)?;
    assert_eq!(dual.surfaces()[0].joints, direct.surfaces()[0].joints);
    let joints = tied.joints();
    for (i, base) in [(0, 0), (6, 9)] {
        assert_eq!(linear.surfaces()[0].joints[i], [8, 7, 6, 5].map(|j| j + base));
        // Coincident copies may use each other's slots for identical bindings.
        let binding = |j: u16| joints[usize::from(j)].binding();
        assert_eq!(dual.surfaces()[0].joints[i].map(binding), [0, 1, 2, 3].map(|j| binding(j + base)));
    }
    // Only the new joints move. The box must follow the selected quartet too.
    let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
    for i in (0..4).chain(9..13) {
        pose[i].origin.x = 8.;
    }
    let figure = dual.figure();
    figure.pose(&pose, &[])?;
    assert_eq!(figure.bounds().position.x, 7.);
    let back = dual.blend(Blend::Linear);
    let figure = back.figure();
    figure.pose(&pose, &[])?;
    assert_eq!(figure.bounds().position.x, -1.);
    assert_eq!(back.surfaces()[0].joints, linear.surfaces()[0].joints);
    assert_eq!(back.surfaces()[0].weights, linear.surfaces()[0].weights);
    for method in [Skinning::Dual, Skinning::Mixed] {
        let back = skin_with(&tied, &[], method, 4, None)?.blend(Blend::Linear);
        assert_eq!(back.surfaces()[0].joints, linear.surfaces()[0].joints);
        assert_eq!(back.surfaces()[0].weights, linear.surfaces()[0].weights);
    }
    Ok(())
}

#[test]
fn skin_branches_stay_linear_and_their_neighbours_fade_over_three_rounds() {
    let mut model = Model::default();
    for parent in [None, Some(0), Some(0)] {
        model.nodes.push(agentengine_assets::Node {
            name: String::new(),
            id: None,
            parent,
            transform: Transform3D::IDENTITY,
            visible: true,
            mesh: Some(0),
        });
    }
    let surface = Surface {
        positions: vec![Vec3::ZERO, Vec3::UP, Vec3::RIGHT],
        indices: vec![0, 1, 2, 2, 1, 0],
        ..Surface::default()
    };
    let own = Bends {
        joints: vec![[0, 1, 0, 0], [1, 2, 0, 0], [2, 0, 0, 0]],
        weights: vec![[32767. / 65535., 32768. / 65535., 0., 0.]; 3],
        ..Bends::default()
    };
    // Each round leaves the middle at zero and multiplies both ends by 2/3.
    let mut bends = [own.clone()];
    let joints = model.joints();
    reconcile(
        std::slice::from_ref(&surface),
        &mut bends,
        &binding_slots(&joints),
        &mut Alternates::new(),
        Seams::Mixed(&model, &joints),
    );
    assert_eq!(bends[0].dual, [76, 0, 76]);

    // Another surface shares the first vertex, with its own normal and neighbours, and the
    // joint order reversed. Its copy must describe exactly the same path.
    let split = Surface {
        positions: vec![Vec3::new(-0., 0., 0.), Vec3::DOWN, Vec3::LEFT],
        normals: vec![Vec3::BACK; 3],
        indices: vec![0, 1, 2],
        ..Surface::default()
    };
    let mut other = own.clone();
    other.joints = vec![[1, 0, 0, 0]; 3];
    let mut bends = [own, other];
    reconcile(
        &[surface, split],
        &mut bends,
        &binding_slots(&joints),
        &mut Alternates::new(),
        Seams::Mixed(&model, &joints),
    );
    let byte = bends[0].dual[0];
    assert!(byte > 0 && byte < 255);
    assert_eq!(byte, bends[1].dual[0]);
    assert_eq!(bends[0].dual[1], 0);
}

#[test]
fn skin_seams_recognize_a_tie_across_quartets_but_keep_distinct_weights_apart() {
    // Eight equal weights as read back from two cooked quartets.
    let extra = [8192. / 65535.; 4];
    let first = [16383., 16384., 16384., 16384.].map(|w| w / 65535. * (1. - extra.iter().sum::<f32>()));
    let mut own = Bends {
        joints: vec![[0, 1, 2, 3], [7, 1, 2, 3]],
        weights: vec![first; 2],
        more: vec![([4, 5, 6, 7], extra), ([4, 5, 6, 0], extra)],
        ..Default::default()
    };
    let bindings = [0, 1, 2, 3, 4, 5, 6, 7];
    assert_eq!(seam_key(&own, 0, &bindings, false), seam_key(&own, 1, &bindings, false));
    for row in &mut own.weights {
        row[0] += 0.01;
        row[1] -= 0.01;
    }
    assert_ne!(seam_key(&own, 0, &bindings, false), seam_key(&own, 1, &bindings, false));
}

#[cfg(test)]
fn pivot_triangles(bytes: Vec<u8>) -> Result<Model> {
    let text = r#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{},{},{}],
        "skins":[{"joints":[1,2,3,4,5]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}}]}],
        "buffers":[{"uri":"points.bin","byteLength":156}],
        "bufferViews":[{"buffer":0,"byteLength":156,"byteStride":52}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5126,"type":"VEC4","byteOffset":16,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":32,"count":3},
            {"bufferView":0,"componentType":5126,"type":"VEC4","byteOffset":36,"count":3}]
    }"#;
    let text = text
        .replace("156", &bytes.len().to_string())
        .replace("\"count\":3", &format!("\"count\":{}", bytes.len() / 52));
    Ok(agentengine_assets::read_gltf("pivot.gltf", text.as_bytes(), |_| Some(bytes.clone()))?.model)
}

#[cfg(test)]
pub(crate) fn pivot_model(exact: bool) -> Result<Model> {
    // Near ties put the winner after a zero. Exact ties permute the first four.
    // Only the origin needs a fifth joint, so both layouts see the same edge.
    let mut bytes = Vec::new();
    for p in [Vec3::UP, Vec3::ZERO, Vec3::new(0.001, 1., 0.)] {
        let delta = if p.x == 0. { 1. / 1_048_576. } else { 1. / 32768. };
        let fifth = if p == Vec3::ZERO { 0.01 } else { 0. };
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        if exact {
            bytes.extend(if p.x == 0. { [0, 3, 1, 2] } else { [1, 3, 0, 2] });
            bytes.extend([0.25; 4].into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([4, 0, 0, 0]);
            bytes.extend([fifth, 0., 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        } else {
            bytes.extend([1, 2, 3, 4]);
            bytes.extend([0.25, 0.25, 0.25 - delta, 0.].into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([0, 4, 0, 0]);
            bytes.extend([0.25 + delta, fifth, 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        }
    }
    pivot_triangles(bytes)
}

#[cfg(test)]
fn split_triangles(five: bool) -> Result<Model> {
    let mut bytes = Vec::new();
    for (second, side) in [(false, Vec3::LEFT), (true, Vec3::RIGHT)] {
        let delta = if second { 1. / 1_048_576. } else { 0. };
        let (ids, weights, fifth, extra) = if five {
            let (a, b) = if second { (4, 3) } else { (3, 4) };
            ([0, 1, 2, a], [0.25, 0.25, 0.2, 0.150001], b, 0.149999)
        } else {
            ([1, 3, 0, 2], [0.25 + delta, 0.25, 0.25, 0.25 - delta], 4, 0.)
        };
        for p in [Vec3::UP, Vec3::ZERO, side] {
            bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
            bytes.extend(ids);
            bytes.extend(weights.into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([fifth, 0, 0, 0]);
            bytes.extend([extra, 0., 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        }
    }
    pivot_triangles(bytes)
}

#[cfg(test)]
fn seam_gap(suit: &Skin, pose: &[Transform3D]) -> Result<f64> {
    let figure = suit.figure();
    figure.pose(pose, &[])?;
    let mesh = figure.mesh();
    let points = mesh.points(0);
    Ok((points[0] - points[3]).length())
}

#[test]
fn skin_switch_to_dual_reconciles_exact_and_rounded_copies() -> Result<()> {
    let model = split_triangles(false)?;
    let plain = skin(&model, &[])?;
    let direct = skin_with(&model, &[], Skinning::Dual, 4, None)?;
    let mut pose = vec![Transform3D::IDENTITY; plain.joints()];
    for (joint, angle) in [(1, 120_f64), (2, -120_f64)] {
        pose[joint].basis = agentengine_core::Quat::from_axis_angle(Vec3::RIGHT, angle.to_radians()).into();
    }
    let mut switched = plain.clone();
    assert_eq!(seam_gap(&direct, &pose)?, 0.);
    for _ in 0..3 {
        switched = switched.blend(Blend::Dual);
        let gap = seam_gap(&switched, &pose)?;
        eprintln!("switch to dual, coincident copies {gap} m apart");
        assert_eq!(gap, 0.);
        assert_eq!(switched.surfaces()[0].joints, direct.surfaces()[0].joints);
        switched = switched.blend(Blend::Linear);
        assert_eq!(switched.surfaces()[0].joints, plain.surfaces()[0].joints);
    }
    Ok(())
}

#[test]
fn skin_switch_to_linear_restores_both_quartets_at_a_seam() -> Result<()> {
    let model = split_triangles(true)?;
    let plain = skin_with(&model, &[], Skinning::Linear, 8, None)?;
    let mut pose = vec![Transform3D::IDENTITY; plain.joints()];
    pose[4].origin = Vec3::RIGHT;
    let reference = seam_gap(&plain, &pose)?;
    assert_eq!(reference, 0.);
    let same = |a: &Skin, b: &Skin| {
        let (a, b) = (&a.surfaces()[0], &b.surfaces()[0]);
        assert_eq!(a.joints, b.joints);
        assert_eq!(a.weights, b.weights);
        assert_eq!(a.more, b.more);
    };
    for method in [Skinning::Dual, Skinning::Mixed] {
        let direct = skin_with(&model, &[], method, 8, None)?;
        same(&plain.clone().blend(Blend::Dual), &direct);
        let mut switched = direct.clone();
        for _ in 0..3 {
            switched = switched.blend(Blend::Linear);
            let gap = seam_gap(&switched, &pose)?;
            eprintln!("{method:?} to linear, direct {reference} m, switched {gap} m");
            assert_eq!(gap, reference);
            same(&switched, &plain);
            switched = switched.blend(Blend::Dual);
            same(&switched, &direct);
            assert_eq!(switched.surfaces()[0].dual, direct.surfaces()[0].dual);
        }
    }
    Ok(())
}

#[cfg(test)]
fn ordered_palette(model: &Model, limit: u8, spread: &Spread<'_>) -> Result<Skin> {
    let calls = std::cell::Cell::new(0);
    let apply = |p, j: &mut [u16], w: &mut [f32]| {
        calls.set(calls.get() + 1);
        spread(p, j, w);
    };
    let palette = || Palette { joints: model.joints().len() + 1, spread: &apply };
    let load = |method| skin_with(model, &[], method, limit, Some(palette()));
    let linear = load(Skinning::Linear)?;
    let dual = load(Skinning::Dual)?;
    let mixed = load(Skinning::Mixed)?;
    let compare = |a: &Skin, b: &Skin| {
        let (a, b) = (&a.surfaces()[0], &b.surfaces()[0]);
        assert_eq!(a.joints, b.joints);
        assert_eq!(a.weights, b.weights);
        assert_eq!(a.more, b.more);
    };
    for mut suit in [linear.clone(), dual.clone(), mixed] {
        let shares = suit.surfaces()[0].dual.clone();
        for blend in [Blend::Dual, Blend::Linear, Blend::Dual, Blend::Linear] {
            suit = suit.blend(blend);
            compare(&suit, if blend == Blend::Dual { &dual } else { &linear });
            assert_eq!(suit.surfaces()[0].dual, shares);
        }
    }
    assert_eq!(calls.get(), 3 * linear.surfaces()[0].joints.len());
    Ok(dual)
}

#[cfg(test)]
fn opposed_turns(model: &Model) -> Vec<Transform3D> {
    let mut pose = vec![Transform3D::IDENTITY; model.joints().len() + 1];
    for (joint, angle) in [(1, 120_f64), (2, -120_f64)] {
        pose[joint].basis = agentengine_core::Quat::from_axis_angle(Vec3::RIGHT, angle.to_radians()).into();
    }
    pose
}

#[cfg(test)]
fn joint_orders() -> Vec<[u16; 4]> {
    let mut orders = Vec::new();
    for a in 0..4 {
        for b in 1..4 {
            for c in 2..4 {
                let mut ids = [0, 1, 2, 3];
                ids.swap(0, a);
                ids.swap(1, b);
                ids.swap(2, c);
                orders.push(ids);
            }
        }
    }
    orders
}

#[test]
fn skin_order_every_four_way_tie_carries_edits_by_identity() {
    let ordered = [0, 1, 2, 3];
    let weights = [16383., 16384., 16384., 16384.].map(|w| w / 65535.);
    let row = Bends { joints: vec![ordered], weights: vec![weights], ..Default::default() }.row(0);
    let orders = joint_orders();
    for &source in &orders {
        let mut before = row;
        before.joints = source;
        for i in 0..4 {
            let mut edit = before;
            edit.edit(|j, w| {
                j[i] = 6;
                w[i] = 0.125;
            });
            let mut expected = row;
            expected.edit(|j, w| {
                j[source[i] as usize] = 6;
                w[source[i] as usize] = 0.125;
            });
            assert_eq!(ordered_edit(before, edit, ordered), expected);
        }
        // A binding-relative edit uses the source permutation exactly once.
        for &output in &orders {
            let mut edited = before;
            edited.joints = output;
            let ids = ordered_edit(before, edited, ordered).joints;
            assert_eq!(source.map(|id| ids[usize::from(id)]), output);
        }
    }
}

#[test]
fn skin_order_weight_edit_preserves_the_residual_on_permuted_ties() -> Result<()> {
    let mut bytes = Vec::new();
    for (ids, side) in [([0, 1, 2, 3], Vec3::LEFT), ([2, 0, 1, 3], Vec3::RIGHT)] {
        for p in [Vec3::UP, Vec3::ZERO, side] {
            bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
            bytes.extend(ids);
            bytes.extend([0.25; 4].into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([0; 20]);
        }
    }
    let model = pivot_triangles(bytes)?;
    let change = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
        let i = j.iter().position(|&id| id == 0).unwrap();
        w[i] = 0.125;
    };
    let dual = ordered_palette(&model, 4, &change)?;
    let own = &dual.surfaces()[0];
    let pivots = [0, 3].map(|i| dual.0.pivot(0, i));
    let weights = [0, 3].map(|i| own.weights[i]);
    let gap = seam_gap(&dual, &opposed_turns(&model))?;
    eprintln!("joint 0 set to 0.125, weights {weights:?}, pivots {pivots:?}, gap {gap} m");
    assert_eq!(gap, 0.);
    assert_eq!(weights[0], weights[1]);
    assert_eq!(pivots, [1, 1]);
    Ok(())
}

#[cfg(test)]
fn turned_edge(model: &Model, suit: &Skin) -> Result<([usize; 2], f64)> {
    let rest = &suit.mesh().surfaces()[0].positions;
    let a = rest.iter().position(|&p| p == Vec3::UP).unwrap();
    let b = rest.iter().position(|p| p.x > 0.).unwrap();
    assert!(((rest[a] - rest[b]).length() - 0.001).abs() < 1e-7);
    let figure = suit.figure();
    figure.pose(&opposed_turns(model), &[])?;
    let mesh = figure.mesh();
    let points = mesh.points(0);
    Ok(([a, b], (points[a] - points[b]).length()))
}

#[cfg(test)]
fn short_edge_with_third(third: [u8; 4]) -> Result<Model> {
    weighted_edge(third, [0.3, 0.3, 0.3, 0.1], 0.)
}

#[cfg(test)]
fn weighted_edge(third: [u8; 4], end: [f32; 4], fifth: f32) -> Result<Model> {
    let mut bytes = Vec::new();
    for (p, ids) in [(Vec3::UP, [0, 1, 2, 3]), (Vec3::new(0.001, 1., 0.), [1, 0, 2, 3]), (Vec3::ZERO, third)] {
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        bytes.extend(ids);
        let weights = if p.x > 0. { end } else { [0.3, 0.3, 0.3, 0.1] };
        bytes.extend(weights.into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([4, 0, 0, 0]);
        bytes.extend([fifth, 0., 0., 0.].into_iter().flat_map(f32::to_le_bytes));
    }
    pivot_triangles(bytes)
}

#[cfg(test)]
fn check_group_edge(end: [f32; 4], edit: &Spread<'_>, pivot: u16) -> Result<()> {
    for (limit, fifth) in [(4, 0.), (8, 0.01)] {
        let model = weighted_edge([0, 1, 2, 3], end, fifth)?;
        let suit = ordered_palette(&model, limit, edit)?;
        let (ends, edge) = turned_edge(&model, &suit)?;
        assert_eq!(suit.surfaces()[0].more.is_empty(), limit == 4);
        let pivots = ends.map(|i| suit.0.pivot(0, i));
        let rows = ends.map(|i| suit.surfaces()[0].joints[i]);
        eprintln!("{limit} influences, rows {rows:?}, pivots {pivots:?}, 1 mm edge now {edge} m");
        assert_eq!(pivots, [pivot; 2]);
        assert!((edge - 0.001).abs() < 1e-7);
    }
    Ok(())
}

#[test]
fn skin_groups_exchanging_two_bindings_preserves_the_pivot() -> Result<()> {
    for collide in [false, true] {
        check_group_edge(
            [0.3, 0.3, 0.3, 0.1],
            &|p, j, _| {
                for id in j.iter_mut() {
                    *id = match *id {
                        0 => 3,
                        3 => 0,
                        other => other,
                    };
                }
                if collide && p == Vec3::ZERO {
                    j.swap(0, 1);
                }
            },
            3,
        )?;
    }
    Ok(())
}

#[test]
fn skin_groups_editing_a_third_point_does_not_reorder_an_edge() -> Result<()> {
    check_group_edge(
        [0.3, 0.3, 0.3, 0.1],
        &|p, j, _| {
            if p == Vec3::ZERO {
                j.swap(0, 1);
                j[3] = 4;
            }
        },
        0,
    )
}

#[test]
fn skin_groups_an_identical_third_point_output_keeps_an_untouched_edge() -> Result<()> {
    check_group_edge(
        [0.3, 0.3, 0.3, 0.1],
        &|p, j, _| {
            if p == Vec3::ZERO {
                j.swap(0, 1);
            }
        },
        0,
    )?;
    let model = weighted_edge([0, 1, 2, 3], [0.31, 0.31, 0.31, 0.07], 0.)?;
    let (ids, amounts) = model.influences(&model.meshes[0].surfaces[0]).into_iter().find(|r| r.0[0] == 1).unwrap();
    let suit = ordered_palette(&model, 4, &|p, j, w| {
        if p == Vec3::ZERO {
            j.copy_from_slice(&ids);
            w.copy_from_slice(&amounts);
        }
    })?;
    let (ends, edge) = turned_edge(&model, &suit)?;
    let pivots = ends.map(|i| suit.0.pivot(0, i));
    eprintln!("copied heavier endpoint, pivots {pivots:?}, 1 mm edge now {edge} m");
    assert_eq!(pivots, [0, 0]);
    assert!((edge - 0.001).abs() < 1e-7);
    Ok(())
}

#[test]
fn skin_groups_a_shared_order_continues_across_faces() {
    let a = [0, 1, 2, 3];
    let b = [1, 0, 2, 3];
    for indices in [vec![0, 1, 2, 2, 1, 3], vec![2, 1, 3, 0, 1, 2]] {
        // Corner two writes the order already present at one and three.
        // An independent triangle explicitly requests that same order.
        let surface = Surface {
            positions: vec![
                Vec3::UP,
                Vec3::RIGHT,
                Vec3::ZERO,
                Vec3::DOWN,
                Vec3::BACK,
                Vec3::BACK + Vec3::UP,
                Vec3::BACK + Vec3::RIGHT,
            ],
            indices: [indices, vec![4, 5, 6]].concat(),
            ..Surface::default()
        };
        let mut own =
            Bends { joints: vec![a, b, a, b, a, b, a], weights: vec![[0.3, 0.3, 0.3, 0.1]; 7], ..Bends::default() };
        let mut dual = Alternates::from_iter([1, 3, 5].map(|i| ((0, i), own.row(0))));
        let ties: Vec<_> = (0..7).map(|i| Ties { at: (0, i), cutoff: 4..4 }).collect();
        let edit = |p: Vec3, j: &mut [u16], _: &mut [f32]| {
            if p == Vec3::ZERO || p.z != 0. {
                j.copy_from_slice(&b);
            }
        };
        apply_palette(&[surface], std::slice::from_mut(&mut own), &mut dual, &ties, &[0, 1, 2, 3], &edit);
        let result = [0, 1, 2, 3, 4, 5, 6].map(|i| dual.get(&(0, i)).map_or(own.joints[i], |r| r.joints));
        assert_eq!(own.joints, [a, b, b, b, b, b, b]);
        assert_eq!(result, [a, a, b, a, b, b, b]);
    }
}

#[test]
fn skin_groups_a_common_output_can_start_with_different_weights() -> Result<()> {
    check_group_edge(
        [0.31, 0.31, 0.31, 0.07],
        &|_, j, w| {
            j[..4].copy_from_slice(&[0, 1, 2, 6]);
            w[..4].fill(0.25);
        },
        0,
    )
}

#[test]
fn skin_groups_a_common_output_can_copy_a_cooked_residual() -> Result<()> {
    let model = weighted_edge([0, 1, 2, 3], [0.31, 0.31, 0.31, 0.07], 0.)?;
    let weights = model.influences(&model.meshes[0].surfaces[0])[0].1;
    assert!(weights[0] < weights[1], "{weights:?}");
    let suit = ordered_palette(&model, 4, &|_, j, w| {
        j.copy_from_slice(&[0, 1, 2, 6]);
        w.copy_from_slice(&weights);
    })?;
    let (ends, edge) = turned_edge(&model, &suit)?;
    let pivots = ends.map(|i| suit.0.pivot(0, i));
    eprintln!("same cooked residual {weights:?}, pivots {pivots:?}, 1 mm edge now {edge} m");
    assert_eq!(pivots, [0, 0]);
    assert!((edge - 0.001).abs() < 1e-7);
    Ok(())
}

#[test]
fn skin_guard_proportional_weights_keep_the_cooked_winner() -> Result<()> {
    let model = pivot_model(false)?;
    for limit in [4, 8] {
        for scale in [0.5, 2., 0.3] {
            let suit = ordered_palette(&model, limit, &|_, _, w| {
                for weight in w {
                    *weight *= scale;
                }
            })?;
            let (ends, edge) = turned_edge(&model, &suit)?;
            let pivots = ends.map(|i| suit.0.pivot(0, i));
            eprintln!("{limit} influences scaled by {scale}, pivots {pivots:?}, 1 mm edge now {edge} m");
            assert_eq!(pivots, [0, 0]);
            assert!((edge - 0.001).abs() < 1e-7);
        }
        // A new binding survives a common scale. Raising just the second
        // weight by one float on one endpoint is a real redistribution.
        let extra = model.joints().len() as u16;
        let suit = ordered_palette(&model, limit, &|p, j, w| {
            j[0] = extra;
            w.iter_mut().for_each(|weight| *weight *= 0.5);
            if p == Vec3::UP {
                w[1] = f32::from_bits(w[1].to_bits() + 1);
            }
        })?;
        let (ends, _) = turned_edge(&model, &suit)?;
        assert_eq!(ends.map(|i| suit.surfaces()[0].joints[i][0]), [extra; 2]);
        assert_eq!(ends.map(|i| suit.0.pivot(0, i)), [1, extra]);
    }
    Ok(())
}

#[test]
fn skin_guard_scaling_preserves_the_residual_slot_on_reordered_ties() -> Result<()> {
    for model in [pivot_model(true)?, short_edge_with_third([0, 1, 2, 3])?] {
        for limit in [4, 8] {
            let suit = ordered_palette(&model, limit, &|_, _, w| {
                // On the three-way tie the first ratio rounds one float away.
                for weight in w {
                    *weight *= 15. / 70000.;
                }
            })?;
            let (ends, edge) = turned_edge(&model, &suit)?;
            let rows = ends.map(|i| suit.surfaces()[0].weights[i]);
            eprintln!("scaled exact tie, rows {rows:?}, 1 mm edge now {edge} m");
            assert_eq!(rows[0], rows[1]);
            assert_eq!(ends.map(|i| suit.0.pivot(0, i)), [0, 0]);
            assert!((edge - 0.001).abs() < 1e-7);
        }
    }
    Ok(())
}

#[test]
fn skin_groups_an_untied_row_can_copy_a_cooked_residual() -> Result<()> {
    let model = pivot_model(false)?;
    let surface = &model.meshes[0].surfaces[0];
    assert!(model.tied_quartets(surface, &model.joints()).next().is_none());
    let weights = model.influences(surface)[0].1;
    assert_eq!(weights, [16383., 16384., 16384., 16384.].map(|w| w / 65535.));
    for limit in [4, 8] {
        let copy = |_: Vec3, _: &mut [u16], w: &mut [f32]| w[..4].copy_from_slice(&weights);
        let suit = ordered_palette(&model, limit, &copy)?;
        let (ends, edge) = turned_edge(&model, &suit)?;
        let own = &suit.surfaces()[0];
        assert_eq!(own.more.is_empty(), limit == 4);
        assert_eq!(own.joints[ends[0]], own.joints[ends[1]]);
        assert_eq!(own.weights[ends[0]], own.weights[ends[1]]);
        let pivots = ends.map(|i| suit.0.pivot(0, i));
        eprintln!("{limit} influences, untied rows {weights:?}, pivots {pivots:?}, 1 mm edge now {edge} m");
        assert_eq!(pivots, [0, 0]);
        assert!((edge - 0.001).abs() < 1e-7);

        // A different authored weight must still be able to change the winner.
        let different = ordered_palette(&model, limit, &|p, j, w| {
            copy(p, j, w);
            if p.x > 0. {
                w[1] = f32::from_bits(w[1].to_bits() + 1);
            }
        })?;
        assert_eq!(ends.map(|i| different.0.pivot(0, i)), [0, 1]);
    }
    Ok(())
}

#[test]
fn skin_groups_a_reversed_middle_pair_still_supplies_the_cutoff() -> Result<()> {
    for reverse in [false, true] {
        for (rows, weights, both) in [
            ([[0, 1, 2, 3], [0, 2, 1, 4]], [115, 60, 60, 10], true),
            // The untied supplier has the requested binding in slot two.
            ([[0, 1, 3, 2], [0, 1, 2, 4]], [140, 55, 20, 20], false),
        ] {
            let model = cutoff_copies(reverse, rows, weights, both)?;
            let suit = ordered_palette(&model, 4, &|_, j, _| {
                for id in j.iter_mut().filter(|id| **id == 3) {
                    *id = 6;
                }
            })?;
            let mut pose = vec![Transform3D::IDENTITY; suit.joints()];
            pose[3].origin = Vec3::RIGHT;
            let gap = seam_gap(&suit, &pose)?;
            pose[3].origin = Vec3::ZERO;
            pose[6].origin = Vec3::RIGHT;
            let moved = seam_gap(&suit, &pose)?;
            let rows = [0, 3].map(|i| suit.surfaces()[0].joints[i]);
            eprintln!("reversed middle pair, rows {rows:?}, gap {gap} m on joint 3, {moved} m on joint 6");
            assert_eq!([gap, moved], [0.; 2]);
            assert!(rows.iter().all(|j| j.contains(&6) && !j.contains(&3)));
        }
    }
    Ok(())
}

#[test]
fn skin_joined_an_unrelated_replacement_keeps_a_short_edge() -> Result<()> {
    let model = short_edge_with_third([1, 0, 2, 4])?;
    let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| {
        for id in j.iter_mut().filter(|id| **id == 4) {
            *id = 3;
        }
    };
    let suit = ordered_palette(&model, 4, &replace)?;
    let (ends, edge) = turned_edge(&model, &suit)?;
    let pivots = ends.map(|i| suit.0.pivot(0, i));
    eprintln!("unrelated replacement, pivots {pivots:?}, 1 mm edge now {edge} m");
    assert_eq!(pivots, [0, 0]);
    assert!((edge - 0.001).abs() < 1e-7);
    // A different fourth binding also separates the source from an
    // explicit permutation of the same first three at an unrelated point.
    let model = short_edge_with_third([0, 1, 2, 4])?;
    let reorder = |p: Vec3, j: &mut [u16], _: &mut [f32]| {
        if p == Vec3::ZERO {
            j.swap(0, 1);
        }
    };
    let suit = ordered_palette(&model, 4, &reorder)?;
    let (ends, edge) = turned_edge(&model, &suit)?;
    assert_eq!(ends.map(|i| suit.0.pivot(0, i)), [0, 0]);
    assert!((edge - 0.001).abs() < 1e-7);
    Ok(())
}

#[test]
fn skin_joined_a_cutoff_cannot_restore_a_replaced_binding() -> Result<()> {
    let model = cutoff_triangles(false)?;
    let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| {
        for id in j.iter_mut().filter(|id| **id == 3) {
            *id = 6;
        }
    };
    let suit = ordered_palette(&model, 4, &replace)?;
    let mut pose = vec![Transform3D::IDENTITY; suit.joints()];
    pose[3].origin = Vec3::RIGHT;
    let gap = seam_gap(&suit, &pose)?;
    let rows = [0, 3].map(|i| suit.surfaces()[0].joints[i]);
    eprintln!("fourth place replaced, rows {rows:?}, gap {gap} m");
    assert_eq!(gap, 0.);
    assert_eq!(rows, [[0, 1, 2, 6]; 2]);
    Ok(())
}

#[test]
fn skin_joined_a_partial_cutoff_edit_follows_the_selected_binding_at_that_point() -> Result<()> {
    for reverse in [false, true] {
        for both in [true, false] {
            let model = cutoff_copies(reverse, [[0, 1, 2, 3], [0, 1, 2, 4]], [110, 80, 45, 10], both)?;
            for target in [3, 4] {
                let edit = |p: Vec3, j: &mut [u16], w: &mut [f32]| {
                    if p == Vec3::UP && j[3] == target {
                        j[3] = 6;
                        w[3] *= 0.5;
                    }
                };
                let dual = ordered_palette(&model, 4, &edit)?;
                let source = skin(&model, &[])?;
                let linear = dual.clone().blend(Blend::Linear);
                let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
                pose[6].origin = Vec3::RIGHT;
                assert_eq!(seam_gap(&dual, &pose)?, 0.);
                for (i, &p) in dual.mesh().surfaces()[0].positions.iter().enumerate() {
                    let raw = source.surfaces()[0].joints[i][3];
                    let replaced = p == Vec3::UP && raw == target;
                    assert_eq!(linear.surfaces()[0].joints[i][3], if replaced { 6 } else { raw });
                    let changed = p == Vec3::UP && target == 3;
                    let own = &dual.surfaces()[0];
                    assert_eq!(own.joints[i][3], if changed { 6 } else { 3 });
                    let expected = if changed { 5. / 240. } else { 10. / 245. };
                    assert!((own.weights[i][3] - expected).abs() < 2. / 65535.);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn skin_bindings_a_finished_permutation_keeps_a_short_edge() -> Result<()> {
    let model = pivot_model(true)?;
    // Both ends change, then only one or the other needs changing.
    for output in [[1, 0, 2, 3], [0, 3, 1, 2], [1, 3, 0, 2]] {
        let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| j[..4].copy_from_slice(&output);
        for limit in [4, 8] {
            let dual = ordered_palette(&model, limit, &replace)?;
            let (ends, edge) = turned_edge(&model, &dual)?;
            let rows = ends.map(|i| dual.surfaces()[0].joints[i]);
            let pivots = ends.map(|i| dual.0.pivot(0, i));
            eprintln!("{limit} influences, identical edit, rows {rows:?}, pivots {pivots:?}, 1 mm edge now {edge} m");
            assert_eq!(rows, [output; 2]);
            assert_eq!(pivots, [output[0]; 2]);
            assert!((edge - 0.001).abs() < 1e-7);
        }
    }
    Ok(())
}

#[test]
fn skin_bindings_finished_orders_agree_on_distinct_points_in_either_mesh_order() -> Result<()> {
    // Each triangle starts in a different permutation of one exact tie.
    let orders = joint_orders();
    let mut bytes = Vec::new();
    for (i, ids) in orders.iter().chain(&orders).enumerate() {
        for p in [Vec3::UP, Vec3::ZERO, Vec3::RIGHT] {
            let point = p + Vec3::RIGHT * (i * 2) as f64;
            bytes.extend(point.to_array().into_iter().flat_map(f32::to_le_bytes));
            bytes.extend(ids.map(|j| j as u8));
            bytes.extend([0.25; 4].into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([4, 0, 0, 0]);
            let fifth = if p == Vec3::ZERO { 0.01 } else { 0. };
            bytes.extend([fifth, 0., 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        }
    }
    let mut model = pivot_triangles(bytes)?;
    let other = model.nodes.len() as u32;
    // Two disjoint vertex ranges share the same triangle indices. Each
    // written order occurs once per mesh, with different physical inputs.
    let first = &mut model.meshes[0].surfaces[0];
    first.vertices /= 2;
    first.indices /= 2;
    first.lods.clear();
    model.meshes.push(model.meshes[0].clone());
    let second = &mut model.meshes[1].surfaces[0];
    second.first_vertex += second.vertices;
    model.nodes.push(model.nodes[0].clone());
    let mut skin = model.skins[0].clone();
    skin.joints.swap(0, 1);
    skin.inverse_binds.swap(0, 1);
    model.skins.push(skin);
    let bindings = binding_slots(&model.joints());
    for [a, b] in [[0, other], [other, 0]] {
        model.nodes[a as usize].mesh = Some(0);
        model.nodes[b as usize].mesh = Some(1);
        model.skins[0].nodes = vec![a];
        model.skins[1].nodes = vec![b];
        for limit in [4, 8] {
            for offset in 0..orders.len() {
                let output = |p: Vec3| orders[(p.x as usize / 2 + offset) % orders.len()];
                let write = |p: Vec3, j: &mut [u16], _: &mut [f32]| {
                    let start = if j[0] < 5 { 0 } else { 5 };
                    for (slot, id) in j.iter_mut().zip(output(p)) {
                        *slot = (start..start + 5).find(|&k| bindings[k] == id).unwrap() as u16;
                    }
                };
                let palette = Palette { joints: bindings.len(), spread: &write };
                let dual = skin_with(&model, &[], Skinning::Dual, limit, Some(palette))?;
                let own = &dual.surfaces()[0];
                assert_eq!(own.joints.len(), 2 * 3 * orders.len());
                for (i, row) in own.joints.iter().enumerate() {
                    let expected = output(dual.mesh().surfaces()[0].positions[i]);
                    assert_eq!(row.map(|id| bindings[usize::from(id)]), expected);
                    assert_eq!(bindings[usize::from(dual.0.pivot(0, i))], expected[0]);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn skin_bindings_strongest_and_cutoff_ties_keep_their_own_weights() -> Result<()> {
    let mut intact = true;
    for reverse in [false, true] {
        let model = weighted_cutoff(reverse, [1, 0, 2], [105, 105, 25, 10])?;
        let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| j.copy_from_slice(&[3, 0, 2, 1]);
        let dual = ordered_palette(&model, 4, &replace)?;
        let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
        pose[3].origin = Vec3::RIGHT;
        let gap = seam_gap(&dual, &pose)?;
        let rows = [0, 3].map(|i| dual.surfaces()[0].joints[i]);
        let own = &dual.surfaces()[0];
        let moved = [0, 3].map(|i| own.parts(i).find(|&(id, _)| id == 3).map_or(0., |(_, w)| w));
        eprintln!("both ties reversed={reverse}, rows {rows:?}, joint 3 weights {moved:?}, gap {gap} m");
        intact &= gap == 0.
            && own.joints.iter().all(|&ids| ids == [3, 0, 2, 1])
            && moved.iter().all(|&w| (w - 105. / 245.).abs() < 2. / 65535.);
    }
    assert!(intact);
    Ok(())
}

#[test]
fn skin_bindings_a_single_edit_cannot_link_independent_ties() {
    let before = Bends {
        joints: vec![[1, 0, 2, 4]],
        weights: vec![[105., 105., 25., 10.].map(|w| w / 245.)],
        ..Default::default()
    }
    .row(0);
    let ordered = [0, 1, 2, 3];
    for output in joint_orders() {
        let mut edited = before;
        edited.joints = output;
        let actual = ordered_edit(before, edited, ordered);
        // Only slots zero and one can exchange their existing bindings.
        edited.joints.swap(0, 1);
        assert_eq!(actual, edited);
    }
}

#[test]
fn skin_bindings_an_identity_palette_keeps_exact_and_near_ties_unchanged() -> Result<()> {
    for model in [pivot_model(true)?, pivot_model(false)?, weighted_cutoff(true, [1, 0, 2], [105, 105, 25, 10])?] {
        for limit in [4, 8] {
            for method in [Skinning::Linear, Skinning::Dual, Skinning::Mixed] {
                let stock = skin_with(&model, &[], method, limit, None)?;
                let palette = Palette { joints: stock.joints(), spread: &|_, _, _| {} };
                let edited = skin_with(&model, &[], method, limit, Some(palette))?;
                for blend in [Blend::Linear, Blend::Dual] {
                    let a = stock.clone().blend(blend);
                    let b = edited.clone().blend(blend);
                    let (left, right) = (&a.surfaces()[0], &b.surfaces()[0]);
                    assert_eq!(left.dual, right.dual);
                    for i in 0..left.joints.len() {
                        assert_eq!(left.row(i), right.row(i));
                        assert_eq!(left.packed(i), right.packed(i));
                        assert_eq!(a.0.pivot(0, i), b.0.pivot(0, i));
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn skin_order_replacing_the_winner_preserves_a_short_edge() -> Result<()> {
    let model = pivot_model(true)?;
    let extra = model.joints().len() as u16;
    let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| {
        for id in j {
            if *id == 0 {
                *id = extra;
            }
        }
    };
    let mut intact = true;
    for limit in [4, 8] {
        let dual = ordered_palette(&model, limit, &replace)?;
        let (ends, edge) = turned_edge(&model, &dual)?;
        let pivots = ends.map(|i| dual.0.pivot(0, i));
        eprintln!("{limit} influences, joint 0 replaced, pivots {pivots:?}, 1 mm edge now {edge} m");
        intact &= (edge - 0.001).abs() < 1e-7 && pivots == [extra; 2];
    }
    assert!(intact);
    Ok(())
}

#[test]
fn skin_order_reordered_finished_bindings_agree_across_palettes() -> Result<()> {
    let mut model = cutoff_triangles(true)?;
    let mut other = model.skins[0].clone();
    other.nodes = vec![model.nodes.len() as u32];
    other.joints.swap(3, 4);
    other.inverse_binds.swap(3, 4);
    model.nodes.push(model.nodes[0].clone());
    model.skins.push(other);
    let joints = model.joints();
    let extra = joints.len() as u16;
    let replace = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
        let reverse = joints[usize::from(j[3])].node == 5;
        j[3] = if j[0] == 0 { 4 } else { 8 };
        j[0] = extra;
        if reverse {
            j.swap(1, 2);
            w.swap(1, 2);
        }
    };
    let dual = ordered_palette(&model, 4, &replace)?;
    let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
    for (i, joint) in joints.iter().enumerate() {
        if joint.node == 4 {
            pose[i].origin = Vec3::RIGHT;
        }
    }
    let figure = dual.figure();
    figure.pose(&pose, &[])?;
    let mesh = figure.mesh();
    let points = mesh.points(0);
    let distances = [0, 3, 6, 9].map(|i| (points[i] - points[0]).length());
    eprintln!("reordered cutoff in two palettes, distances {distances:?} m");
    assert_eq!(distances, [0.; 4]);
    for row in &dual.surfaces()[0].joints {
        assert_eq!(row[0], extra);
        assert_eq!(joints[usize::from(row[3])].node, 5);
    }
    Ok(())
}

#[test]
fn skin_order_a_finished_row_overrides_a_conflicting_cutoff() -> Result<()> {
    let mut intact = true;
    for reverse in [false, true] {
        let model = cutoff_triangles(reverse)?;
        let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| j.copy_from_slice(&[6, 1, 2, 4]);
        let dual = ordered_palette(&model, 4, &replace)?;
        let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
        pose[3].origin = Vec3::RIGHT;
        let gap = seam_gap(&dual, &pose)?;
        let ids = &dual.surfaces()[0].joints;
        eprintln!("cutoff reversed={reverse}, rows {ids:?}, gap {gap} m");
        intact &= gap == 0. && ids.iter().all(|&row| row == [6, 1, 2, 4]);
        // Replacing only the first binding leaves the cutoff independent.
        let first = |_: Vec3, j: &mut [u16], _: &mut [f32]| j[0] = 6;
        let independent = ordered_palette(&model, 4, &first)?;
        assert!(independent.surfaces()[0].joints.iter().all(|&row| row == [6, 1, 2, 3]));
    }
    assert!(intact);
    Ok(())
}

#[cfg(test)]
fn palette_triangles() -> Result<Model> {
    let mut bytes = Vec::new();
    for (ids, side) in [([0, 1, 2, 3], Vec3::LEFT), ([1, 0, 2, 3], Vec3::RIGHT)] {
        for p in [Vec3::UP, Vec3::ZERO, side] {
            bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
            bytes.extend(ids);
            bytes.extend([0.25, 0.25, 0.25, 0.1875].into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([4, 0, 0, 0]);
            bytes.extend([0.0625, 0., 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        }
    }
    pivot_triangles(bytes)
}

#[test]
fn skin_edited_binding_stays_replaced_across_quartets() -> Result<()> {
    let model = split_triangles(true)?;
    let extra = model.joints().len();
    let mut pose = vec![Transform3D::IDENTITY; extra + 1];
    pose[4].origin = Vec3::RIGHT;
    let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| {
        for id in j {
            if *id == 4 {
                *id = extra as u16;
            }
        }
    };
    assert!(edited_switches(&model, 8, &pose, &replace)?);
    Ok(())
}

#[test]
fn skin_edited_padding_is_independent_of_a_tie_with_joint_zero() -> Result<()> {
    let mut bytes = Vec::new();
    for p in [Vec3::UP, Vec3::ZERO, Vec3::RIGHT] {
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([1, 0, 0, 0]);
        bytes.extend([0.5, 0.5, 0., 0.].into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([0; 20]);
    }
    let model = pivot_triangles(bytes)?;
    let extra = model.joints().len();
    let add = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
        j[3] = extra as u16;
        w[3] = 0.125;
    };
    let palette = Palette { joints: extra + 1, spread: &add };
    let linear = skin_with(&model, &[], Skinning::Linear, 4, Some(palette))?;
    assert_eq!(linear.surfaces()[0].joints[0], [1, 0, 0, extra as u16]);
    let dual = linear.blend(Blend::Dual);
    assert_eq!(dual.surfaces()[0].joints[0], [0, 1, 0, extra as u16]);
    Ok(())
}

#[test]
fn skin_edited_copies_share_the_pivot_even_if_only_one_changed_weight() -> Result<()> {
    let mut bytes = Vec::new();
    for (weights, side) in [([0.25; 4], Vec3::LEFT), ([0.375, 0.25, 0.25, 0.125], Vec3::RIGHT)] {
        for p in [Vec3::UP, Vec3::ZERO, side] {
            bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([0, 1, 2, 3]);
            bytes.extend(weights.into_iter().flat_map(f32::to_le_bytes));
            bytes.extend([0; 20]);
        }
    }
    let model = pivot_triangles(bytes)?;
    // The first triangle already has these weights. Comparing them a second
    // time only on the other triangle would choose joint 1 there.
    let rounded = [16383., 16384., 16384., 16384.].map(|w| w / 65535.);
    let replace = |_: Vec3, _: &mut [u16], w: &mut [f32]| w.copy_from_slice(&rounded);
    for method in [Skinning::Linear, Skinning::Dual, Skinning::Mixed] {
        let palette = Palette { joints: model.joints().len(), spread: &replace };
        let suit = skin_with(&model, &[], method, 4, Some(palette))?.blend(Blend::Dual);
        assert_eq!([0, 3].map(|i| suit.0.pivot(0, i)), [0, 0]);
    }
    Ok(())
}

#[test]
fn skin_edited_identical_rows_keep_the_same_pivot() -> Result<()> {
    let model = palette_triangles()?;
    let extra = model.joints().len();
    let mut pose = vec![Transform3D::IDENTITY; extra + 1];
    for (joint, angle) in [(1, 120_f64), (2, -120_f64)] {
        pose[joint].basis = agentengine_core::Quat::from_axis_angle(Vec3::RIGHT, angle.to_radians()).into();
    }
    let replace = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
        j[..4].copy_from_slice(&[0, 1, 2, 3]);
        w[..4].fill(0.25);
        if j.len() == 8 {
            j[4..].copy_from_slice(&[extra as u16, 0, 0, 0]);
            w[3..].copy_from_slice(&[0.1875, 0.0625, 0., 0., 0.]);
        }
    };
    let four = edited_switches(&model, 4, &pose, &replace)?;
    let eight = edited_switches(&model, 8, &pose, &replace)?;
    assert!(four && eight);
    Ok(())
}

#[cfg(test)]
fn edited_switches(model: &Model, limit: u8, pose: &[Transform3D], spread: &Spread<'_>) -> Result<bool> {
    let source = skin_with(model, &[], Skinning::Linear, limit, None)?;
    let calls = std::cell::Cell::new(0);
    let apply = |p, j: &mut [u16], w: &mut [f32]| {
        let (raw, _) = source.surfaces()[0].row(calls.get() % 6).slots();
        assert_eq!(j, &raw[..j.len()]);
        calls.set(calls.get() + 1);
        spread(p, j, w);
    };
    let load = |method| skin_with(model, &[], method, limit, Some(Palette { joints: pose.len(), spread: &apply }));
    let linear = load(Skinning::Linear)?;
    let dual = load(Skinning::Dual)?;
    let mixed = load(Skinning::Mixed)?;
    let equal = |a: &Skin, b: &Skin| {
        let (a, b) = (&a.surfaces()[0], &b.surfaces()[0]);
        a.joints == b.joints && a.weights == b.weights && a.more == b.more
    };
    let mut same = true;
    for (source, direct, blend) in
        [(&linear, &dual, Blend::Dual), (&dual, &linear, Blend::Linear), (&mixed, &linear, Blend::Linear)]
    {
        let switched = source.clone().blend(blend);
        let gap = seam_gap(&switched, pose)?;
        let pivots = [0, 3].map(|i| switched.0.pivot(0, i));
        eprintln!("{limit} to {blend:?}, direct {} m, switched {gap} m, pivots {pivots:?}", seam_gap(direct, pose)?);
        assert_eq!(seam_gap(direct, pose)?, 0.);
        same &= gap == 0. && equal(&switched, direct);
        let back = switched.blend(source.0.blend);
        same &= equal(&back, source) && seam_gap(&back, pose)? == 0.;
        assert_eq!(back.surfaces()[0].dual, source.surfaces()[0].dual);
    }
    assert_eq!(calls.get(), 18);
    Ok(same)
}

#[test]
fn skin_switch_keeps_first_quartet_ties_when_a_palette_edits_the_fifth_joint() -> Result<()> {
    let model = palette_triangles()?;
    let extra = model.joints().len();
    let mut pose = vec![Transform3D::IDENTITY; extra + 1];
    for (joint, angle) in [(1, 120_f64), (2, -120_f64)] {
        pose[joint].basis = agentengine_core::Quat::from_axis_angle(Vec3::RIGHT, angle.to_radians()).into();
    }
    for (weight, pivot) in [(None, 0), (Some(0.125), 0), (Some(0.375), extra as u16)] {
        let calls = std::cell::Cell::new(0);
        let replace = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
            calls.set(calls.get() + 1);
            j[4] = extra as u16;
            if let Some(weight) = weight {
                w[4] = weight;
            }
        };
        let load = |method| skin_with(&model, &[], method, 8, Some(Palette { joints: extra + 1, spread: &replace }));
        let plain = load(Skinning::Linear)?;
        let direct = load(Skinning::Dual)?;
        let mut switched = plain.clone();
        assert_eq!(plain.surfaces()[0].joints[3], [1, 0, 2, 3]);
        assert_eq!(seam_gap(&direct, &pose)?, 0.);
        for _ in 0..3 {
            switched = switched.blend(Blend::Dual);
            let gap = seam_gap(&switched, &pose)?;
            let pivots = [0, 3].map(|i| switched.0.pivot(0, i));
            eprintln!("fifth joint replaced, weight {weight:?}, switched pivots {pivots:?}, gap {gap} m");
            assert_eq!(gap, 0.);
            assert_eq!(pivots, [pivot; 2]);
            assert_eq!(switched.surfaces()[0].joints, direct.surfaces()[0].joints);
            assert_eq!(switched.surfaces()[0].weights, direct.surfaces()[0].weights);
            assert_eq!(switched.surfaces()[0].more, direct.surfaces()[0].more);
            switched = switched.blend(Blend::Linear);
            assert_eq!(switched.surfaces()[0].joints, plain.surfaces()[0].joints);
            assert_eq!(switched.surfaces()[0].weights, plain.surfaces()[0].weights);
            assert_eq!(switched.surfaces()[0].more, plain.surfaces()[0].more);
            assert_eq!(calls.get(), 12);
        }
    }
    Ok(())
}

#[test]
fn skin_palette_edits_follow_reordered_bindings_and_preserve_the_other_weights() -> Result<()> {
    let mut model = palette_triangles()?;
    let mut other = model.skins[0].clone();
    other.nodes = vec![model.nodes.len() as u32];
    other.joints.swap(0, 1);
    other.inverse_binds.swap(0, 1);
    model.nodes.push(model.nodes[0].clone());
    model.skins.push(other);
    let joints = model.joints();
    let extra = joints.len() as u16;
    for limit in [4, 8] {
        let calls = std::cell::Cell::new(0);
        let spread = |_: Vec3, j: &mut [u16], w: &mut [f32]| {
            calls.set(calls.get() + 1);
            let slot = j.iter().position(|&id| joints[usize::from(id)].node == 2).unwrap();
            j[slot] = extra;
            w[slot] = 0.125;
            if limit == 8 {
                w[4] = 0.375;
            }
        };
        let load =
            |method| skin_with(&model, &[], method, limit, Some(Palette { joints: joints.len() + 1, spread: &spread }));
        let linear = load(Skinning::Linear)?;
        let dual = load(Skinning::Dual)?;
        let mixed = load(Skinning::Mixed)?;
        let raw = &linear.surfaces()[0];
        assert_eq!(raw.joints[0], [0, extra, 2, 3]);
        assert_eq!(raw.joints[3], [extra, 0, 2, 3]);
        assert_eq!(raw.joints[6], [extra, 6, 7, 8]);
        let corrected = &dual.surfaces()[0];
        assert_eq!(corrected.joints[0], [0, extra, 2, 3]);
        if limit == 8 {
            assert!(corrected.more[0].1[0] > 0.3);
        }
        for mut suit in [linear.clone(), dual.clone(), mixed] {
            for blend in [Blend::Dual, Blend::Linear, Blend::Dual, Blend::Linear] {
                suit = suit.blend(blend);
                let actual = &suit.surfaces()[0];
                let expected = if blend == Blend::Linear { raw } else { corrected };
                assert_eq!(actual.joints, expected.joints);
                assert_eq!(actual.weights, expected.weights);
                assert_eq!(actual.more, expected.more);
                if blend == Blend::Dual {
                    for i in [0, 3, 6, 9] {
                        assert_eq!(suit.0.pivot(0, i), if limit == 8 { 4 } else { 0 });
                    }
                }
            }
        }
        assert_eq!(calls.get(), 36);
    }
    Ok(())
}

#[test]
fn skin_switch_keeps_a_palette_edit_to_only_the_second_quartet() -> Result<()> {
    let model = split_triangles(true)?;
    let extra = model.joints().len();
    for method in [Skinning::Linear, Skinning::Dual, Skinning::Mixed] {
        let calls = std::cell::Cell::new(0);
        let replace = |_: Vec3, j: &mut [u16], _: &mut [f32]| {
            calls.set(calls.get() + 1);
            j[4] = extra as u16;
        };
        let palette = Palette { joints: extra + 1, spread: &replace };
        let mut suit = skin_with(&model, &[], method, 8, Some(palette))?;
        for blend in [Blend::Linear, Blend::Dual, Blend::Linear, Blend::Dual] {
            suit = suit.blend(blend);
            assert!(suit.surfaces()[0].more.iter().all(|(j, _)| j[0] == extra as u16));
            assert_eq!(calls.get(), 6);
        }
    }
    Ok(())
}

#[test]
fn skin_keeps_the_source_pivot_until_a_palette_changes_the_weights() -> Result<()> {
    let model = pivot_model(false)?;
    let plain = skin(&model, &[])?;
    let rows = model.influence_data().as_chunks::<16>().0;
    for (i, p) in plain.mesh().surfaces()[0].positions.iter().enumerate() {
        let row = bytemuck::pod_read_unaligned::<[u16; 8]>(&rows[i]).map(u16::from_le);
        let weights = if p.x == 0. { [16383, 16384, 16384, 16384] } else { [16385, 16384, 16384, 16382] };
        assert_eq!(row[..4], [0, 1, 2, 3]);
        assert_eq!(row[4..], weights);
        assert_eq!(plain.surfaces()[0].packed(i)[0], weights);
    }
    for limit in [4, 8] {
        // The cooker put the residual on the strongest joint. Halving an
        // unrelated weight must not let the rounded runner-up become the pivot.
        let lower = |_: Vec3, _: &mut [u16], w: &mut [f32]| w[3] *= 0.5;
        for method in [Skinning::Linear, Skinning::Dual, Skinning::Mixed] {
            let palette = Palette { joints: plain.joints(), spread: &lower };
            let suit = skin_with(&model, &[], method, limit, Some(palette))?.blend(Blend::Dual);
            let own = &suit.surfaces()[0];
            assert!(own.weights[0][0] < own.weights[0][1]);
            assert_eq!(suit.0.pivot(0, 0), 0);
        }
        let spread = |p: Vec3, _: &mut [u16], w: &mut [f32]| {
            if p.x > 0. {
                w.fill(0.);
                w[1] = 1.;
            }
        };
        let palette = Palette { joints: plain.joints(), spread: &spread };
        let suit = skin_with(&model, &[], Skinning::Dual, limit, Some(palette))?;
        for (i, p) in suit.mesh().surfaces()[0].positions.iter().enumerate() {
            assert_eq!(suit.0.pivot(0, i), u16::from(p.x > 0.));
        }
        let replace = |p: Vec3, j: &mut [u16], _: &mut [f32]| {
            if p.x > 0. {
                j.fill(4);
            }
        };
        let palette = Palette { joints: plain.joints(), spread: &replace };
        let tied = skin_with(&pivot_model(true)?, &[], Skinning::Linear, limit, Some(palette))?;
        let switched = tied.blend(Blend::Dual);
        for (i, p) in switched.mesh().surfaces()[0].positions.iter().enumerate() {
            assert_eq!(switched.0.pivot(0, i), if p.x > 0. { 4 } else { 0 });
        }
    }
    Ok(())
}

#[test]
fn pure_dual_skin_keeps_a_three_way_tie_closed_across_materials() -> Result<()> {
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{},{},{}],
        "skins":[{"joints":[1,2,3]}],
        "materials":[{},{}],
        "meshes":[{"primitives":[
            {"material":0,"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":3}},
            {"material":1,"attributes":{"POSITION":0,"JOINTS_0":2,"WEIGHTS_0":3}}]}],
        "buffers":[{"uri":"points.bin","byteLength":72}],
        "bufferViews":[{"buffer":0,"byteLength":72,"byteStride":24}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":12,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":16,"count":3},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":3,"normalized":true}]
    }"#;
    let mut bytes = Vec::new();
    for p in [Vec3::UP, Vec3::RIGHT, Vec3::BACK] {
        bytes.extend(p.to_array().into_iter().flat_map(f32::to_le_bytes));
        bytes.extend([0, 1, 2, 0, 1, 0, 2, 0, 85, 85, 85, 0]);
    }
    let model = agentengine_assets::read_gltf("split.gltf", text, |_| Some(bytes.clone()))?.model;
    let finishes = materials(&model, |_| Ok(Texture::WHITE))?;
    let plain = skin(&model, &finishes)?;
    let pivots = |suit: &Skin| (0..suit.surfaces().len()).map(|s| suit.0.pivot(s, 0)).collect::<Vec<_>>();
    assert_eq!(pivots(&plain), [0, 1]);
    let dual = skin_with(&model, &finishes, Skinning::Dual, 4, None)?;
    assert_eq!(pivots(&dual), [0, 0]);
    assert!(dual.surfaces().iter().all(|own| own.dual.is_empty()));
    let mut pose = vec![Transform3D::IDENTITY; dual.joints()];
    for (joint, angle) in [(1, 120_f64), (2, -120_f64)] {
        pose[joint].basis = agentengine_core::Quat::from_axis_angle(Vec3::RIGHT, angle.to_radians()).into();
    }
    let figure = dual.figure();
    figure.pose(&pose, &[])?;
    let bent = figure.mesh();
    let a = bent.points(0);
    let b = bent.points(1);
    assert_eq!(a, b);
    assert!(a.iter().any(|p| (*p - Vec3::UP).length() < 1e-5));
    Ok(())
}

#[test]
fn skin_keeps_a_split_uv_closed_when_the_file_reverses_equal_joints() -> Result<()> {
    let text = br#"{
        "asset":{"version":"2.0"},
        "nodes":[{"mesh":0,"skin":0},{"children":[2,3]},{},{}],
        "skins":[{"joints":[1,2,3]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1,"JOINTS_0":2,"WEIGHTS_0":3}}]}],
        "buffers":[{"uri":"points.bin","byteLength":240}],
        "bufferViews":[{"buffer":0,"byteLength":240,"byteStride":40}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"type":"VEC3","count":6},
            {"bufferView":0,"componentType":5126,"type":"VEC2","byteOffset":12,"count":6},
            {"bufferView":0,"componentType":5121,"type":"VEC4","byteOffset":20,"count":6},
            {"bufferView":0,"componentType":5126,"type":"VEC4","byteOffset":24,"count":6}]
    }"#;
    let points = [Vec3::UP, Vec3::ZERO, Vec3::RIGHT, Vec3::UP, Vec3::LEFT, Vec3::BACK];
    let joints = [[0, 1], [1, 2], [2, 0], [1, 0], [1, 0], [1, 0]];
    let mut bytes = Vec::new();
    for (i, (p, [a, b])) in points.into_iter().zip(joints).enumerate() {
        bytes.extend(p.to_array().into_iter().chain([f32::from(i >= 3), 0.]).flat_map(f32::to_le_bytes));
        bytes.extend([a, b, 0, 0]);
        bytes.extend([0.5, 0.5, 0., 0.].into_iter().flat_map(f32::to_le_bytes));
    }
    let model = agentengine_assets::read_gltf("seam.gltf", text, |_| Some(bytes.clone()))?.model;
    let plain = skin(&model, &[])?;
    let surface = &plain.mesh().surfaces()[0];
    let mut split = surface.positions.iter().enumerate().filter_map(|(i, &p)| (p == Vec3::UP).then_some(i));
    let [a, b] = [(); 2].map(|_| split.next().unwrap());
    assert_ne!(surface.uv[a], surface.uv[b]);
    let own = &plain.surfaces()[0];
    assert_eq!(own.joints[a][0], own.joints[b][1]);
    assert_ne!(own.joints[a][0], own.joints[b][0]);
    assert_eq!(own.weights[a], [32767. / 65535., 32768. / 65535., 0., 0.]);
    assert_eq!(own.weights[a], own.weights[b]);

    let mixed = skin_with(&model, &[], Skinning::Mixed, 4, None)?;
    let own = &mixed.surfaces()[0];
    assert_eq!(own.dual[a], own.dual[b]);
    assert!((1..255).contains(&own.dual[a]));
    let figure = mixed.figure();
    let mut pose = vec![Transform3D::IDENTITY; mixed.joints()];
    pose[1].basis = agentengine_core::Quat::from_axis_angle(Vec3::RIGHT, 2.7).into();
    figure.pose(&pose, &[])?;
    let mesh = figure.mesh();
    let points = mesh.points(0);
    assert_eq!(points[a], points[b]);
    Ok(())
}
