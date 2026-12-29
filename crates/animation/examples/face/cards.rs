//! Fifteen drawings share one set of vertices. Even between two keys there is
//! only one outline, with no pair of overlapping cards to fight for depth.
use crate::file::{File, list};
use crate::head::{Head, Space, Vertex, paint};
use crate::mouth::{BANDS, Mouth, NAMES, lips};
use agentengine_animation::Rig;
use agentengine_assets::Gltf;
use agentengine_core::{Fault, Result, Vec2, Vec3, Vec4};
use serde_json::{Value, json};

const STEPS: usize = 36;

/// Return the position of the last child of the head in traversal order.
pub fn add(file: &mut File, source: &Gltf, rig: &Rig, head: &Head, mouth: &Mouth) -> Result<usize> {
    let (parent, bone) = anchor(&file.root, source, head, mouth)?;
    let whole = head.grid * rig.skeleton.rest.place(&rig.skeleton, bone);
    let space = Space { whole, bones: vec![] };
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    let names = &NAMES[..15];
    let mut offsets = vec![Vec::new(); names.len()];
    let mut band = |i: usize, lo: Vertex, hi: Vertex| {
        let k = vertices.len() as u32;
        vertices.extend([lo, hi]);
        if i > 0 {
            triangles.extend([[k - 2, k, k - 1], [k - 1, k, k + 1]]);
        }
    };
    let width = mouth.width;
    let at = mouth.at;
    let sample = |x: f32, y: f32| {
        mouth.part.hit(Vec2::new(at.x + x * width, at.y + y * width)).ok_or_else(|| {
            Fault::new("the mouth extends past the edge of the face")
                .fix("decrease --width or move --mouth towards the middle")
        })
    };
    // Bridge the old smile, taking colour and shading just above and below it.
    // Leave room for a recessed lip or a raised edge in the middle.
    let mut bridge = Vec::new();
    if mouth.painted {
        for i in 0..=STEPS {
            let x = 1.20 * (i as f32 / STEPS as f32 - 0.5);
            let mut pair = [sample(x, -0.16)?, sample(x, 0.15)?];
            let mut lift = 0f32;
            for j in 1..8 {
                let t = j as f32 / 8.;
                let surface = sample(x, -0.16 + 0.31 * t)?;
                lift = lift.max(surface.p.z - pair[0].p.z * (1. - t) - pair[1].p.z * t);
            }
            for v in &mut pair {
                v.color = rgba(paint(source, mouth.part, *v));
                v.p.z += lift + width * 0.01;
                v.uv = Vec2::ZERO;
            }
            bridge.push(pair);
            band(i, pair[0], pair[1]);
            for target in &mut offsets {
                target.extend([Vec3::ZERO; 2]);
            }
        }
    }
    // A straight vertical rail in each column. A target and every blend of two
    // targets lie on the same surface. Fit the rails to the muzzle, including
    // the ridges *between* them, where a chord could sink below the skin.
    let slope = (sample(0., 0.15)?.p.z - sample(0., -0.16)?.p.z) / 0.31;
    let mut heights = Vec::new();
    for k in 0..=STEPS * 4 {
        let x = k as f32 / (STEPS * 4) as f32 - 0.5;
        let mut z = f32::NEG_INFINITY;
        for j in 0..=12 {
            let y = -0.28 + j as f32 * 0.036;
            let mut surface = sample(x, y)?.p.z;
            if mouth.painted {
                let bridge_height = |[a, b]: [Vertex; 2]| a.p.lerp(b.p, f64::from((y + 0.16) / 0.31)).z;
                let u = (x / 1.20 + 0.5) * STEPS as f32;
                let i = u as usize;
                let a = bridge_height(bridge[i]);
                let b = bridge_height(bridge[i + 1]);
                surface = surface.max(a + (b - a) * u.fract());
            }
            z = z.max(surface - slope * y);
        }
        heights.push(z);
    }
    let mut rise = [0f32; STEPS + 1];
    for i in 0..STEPS {
        for j in 1..4 {
            let line = heights[4 * i] + (heights[4 * i + 4] - heights[4 * i]) * j as f32 / 4.;
            let missing = heights[4 * i + j] - line;
            rise[i] = rise[i].max(missing);
            rise[i + 1] = rise[i + 1].max(missing);
        }
    }
    let point = |name: &str, i: usize, row: usize| {
        let x = i as f32 / STEPS as f32 - 0.5;
        let y = lips(name, x)[row];
        let z = heights[4 * i] + rise[i] + width * 0.012 + slope * y;
        Vec3::new(at.x + width * x, at.y + width * y, z)
    };
    for (strip, rgb) in BANDS.into_iter().enumerate() {
        for i in 0..=STEPS {
            let mut pair = [Vertex::default(); 2];
            for (j, v) in pair.iter_mut().enumerate() {
                let row = strip + j;
                v.p = point("", i, row);
                v.n = Vec3::BACK;
                v.color = rgba(Vec3::from(rgb.map(f32::from)) / 255.);
                for (target, name) in offsets.iter_mut().zip(names) {
                    target.push(point(name, i, row) - v.p);
                }
            }
            band(i, pair[0], pair[1]);
        }
    }
    let material = file.mouth_material()?;
    let surface = file.surface(&space, Some(material), &vertices, &triangles, &offsets)?;
    let meshes = list(&mut file.root, "meshes")?;
    let mesh = meshes.len();
    meshes.push(json!({"name":"Mouth","primitives":[surface],"extras":{"targetNames":names}}));
    let nodes = list(&mut file.root, "nodes")?;
    let child = nodes.len();
    nodes.push(json!({"name":"Mouth","mesh":mesh}));
    list(&mut nodes[parent], "children")?.push(child.into());
    let end = rig.skeleton.len();
    Ok((bone + 1..end).find(|&n| !rig.skeleton.is_below(n, bone)).unwrap_or(end))
}

fn rgba(rgb: Vec3) -> Vec4 {
    Vec4::new(rgb.x, rgb.y, rgb.z, 1.)
}

// The reader puts parents before their children. A skin's list of joints is in
// file order in both representations, even when the node numbers differ.
fn anchor(root: &Value, source: &Gltf, head: &Head, mouth: &Mouth) -> Result<(usize, usize)> {
    let part = mouth.part;
    let model = &source.model;
    let missing =
        || Fault::new("cannot locate the head in the GLB").fix("export one copy of the mesh with its armature");
    if let Some((index, skin)) = model.skins.iter().enumerate().find(|(_, s)| s.nodes.contains(&(part.node as u32))) {
        let picked = part.hit(Vec2::new(mouth.at.x, mouth.at.y)).ok_or_else(missing)?;
        let joint = head
            .bone
            .and_then(|bone| skin.joints.iter().position(|i| *i as usize == bone))
            .unwrap_or(usize::from(picked.joints[0].0));
        let node = root["skins"][index]["joints"][joint].as_u64().ok_or_else(missing)? as usize;
        return Ok((node, *skin.joints.get(joint).ok_or_else(missing)? as usize));
    }
    let mut found = root["nodes"]
        .as_array()
        .ok_or_else(missing)?
        .iter()
        .enumerate()
        .filter(|(_, n)| n["mesh"].as_u64() == Some(part.mesh as u64));
    let (node, _) = found.next().ok_or_else(missing)?;
    if found.next().is_some() {
        return Err(missing());
    }
    Ok((node, part.node))
}
