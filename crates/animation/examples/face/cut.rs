//! Split the triangles at the lip line. Give the two banks separate vertices,
//! and sew the inside to those same points, including their skin weights.
use crate::file::File;
use crate::head::{Head, Part, Vertex, interpolate};
use crate::mouth::{BANDS, Eye, Mouth, NAMES, lips};
use agentengine_core::{Fault, Result, Vec2, Vec3, Vec4};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod blink;

#[derive(Default)]
struct Patch {
    vertices: Vec<Vertex>,
    triangles: Vec<[u32; 3]>,
    offsets: [Vec<Vec3>; 20],
}

impl Patch {
    fn surface(mut self, file: &mut File, part: &Part, material: Option<usize>, controls: &[usize]) -> Result<Value> {
        let offsets: Vec<_> = controls.iter().map(|&i| std::mem::take(&mut self.offsets[i])).collect();
        file.surface(&part.space, material, &self.vertices, &self.triangles, &offsets)
    }

    fn push(&mut self, mut v: Vertex, mouth: &Mouth, bank: usize) -> u32 {
        let i = self.vertices.len() as u32;
        let rest = move_by(mouth, v.p, bank, "");
        for (name, shape) in NAMES.iter().zip(&mut self.offsets) {
            let delta = move_by(mouth, v.p, bank, name);
            shape.push(if name.starts_with("mouth") || name.starts_with("eye") { delta } else { delta - rest });
        }
        v.p += rest;
        self.vertices.push(v);
        i
    }

    fn inside(&mut self, edge: &[Vertex], mouth: &Mouth) {
        for (j, rgb) in BANDS.into_iter().enumerate() {
            for (i, &v) in edge.iter().enumerate() {
                let color = Vec4::new(rgb[0] as f32, rgb[1] as f32, rgb[2] as f32, 255.) / 255.;
                let v = Vertex { color, uv: Vec2::ZERO, n: Vec3::BACK, ..v };
                let a = self.push(v, mouth, j);
                self.push(v, mouth, j + 1);
                if i > 0 {
                    self.triangles.extend([[a - 2, a, a - 1], [a - 1, a, a + 1]]);
                }
            }
        }
    }
}

// A smooth fall to zero at the edge of the mark, with no motion on the back of the skull.
fn fade(t: f32) -> f32 {
    let t = t.abs().min(1.);
    1. - t * t * (3. - 2. * t)
}

fn move_by(mouth: &Mouth, p: Vec3, bank: usize, name: &str) -> Vec3 {
    let w = mouth.width;
    let q = (p - mouth.at) / f64::from(w);
    if name.starts_with("eye") {
        let Some(eyes) = mouth.eyes else { return Vec3::ZERO };
        // The figure's left is on the right of the picture.
        return blink::offset(eyes[usize::from(name.ends_with("Left"))], p);
    }
    if name.starts_with("mouthSmile") {
        let side = if name.ends_with("Left") { 1. } else { -1. };
        let d = q - Vec3::new(side * 0.4, 0., 0.);
        let amount = fade(d.length() as f32 / 0.55);
        return Vec3::new(side * 0.05, 0.14, 0.) * f64::from(amount * w);
    }
    let influence = fade(q.y / if q.y > 0. { 0.30 } else { 0.60 })
        * fade((q.x.abs() - 0.5).max(0.) / 0.28)
        * fade((q.z.abs() - 0.45).max(0.) / 0.65);
    let ys = lips(name, q.x);
    let inset = if bank == 0 || bank == 5 { 0. } else { -0.13 * (ys[5] - ys[0]) };
    Vec3::new(0., ys[bank], inset) * f64::from(w * influence)
}

fn blend(a: Vertex, b: Vertex, t: f32) -> Vertex {
    let mut v = interpolate([a, b, a], [f64::from(1. - t), f64::from(t), 0.]);
    let mut shares: Vec<(u16, f32)> = Vec::new();
    for (end, amount) in [(a, 1. - t), (b, t)] {
        for (joint, weight) in end.joints {
            if weight == 0. {
                continue;
            }
            if let Some(entry) = shares.iter_mut().find(|s| s.0 == joint) {
                entry.1 += amount * weight;
            } else {
                shares.push((joint, amount * weight));
            }
        }
    }
    shares.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let sum: f32 = shares.iter().take(4).map(|s| s.1).sum();
    v.joints = std::array::from_fn(|i| shares.get(i).map_or((0, 0.), |&(j, w)| (j, w / sum)));
    v
}

fn split(patch: &mut Patch, inside: &mut Patch, mouth: &Mouth, t: [Vertex; 3]) -> bool {
    if !mouth.part.visible(t) {
        return false;
    }
    let mark = mouth.at;
    let [a, b, c] = t.map(|v| v.p);
    let lo = a.min(b).min(c);
    let hi = a.max(b).max(c);
    let half = mouth.width * 0.5;
    if lo.y > mark.y
        || hi.y < mark.y
        || lo.x > mark.x + half
        || hi.x < mark.x - half
        || hi.z < mark.z - mouth.width * 1.15
    {
        return false;
    }
    let mut edge = Vec::new();
    for i in 0..3 {
        let (a, b) = (t[i], t[(i + 1) % 3]);
        let (d, e) = (a.p.y - mark.y, b.p.y - mark.y);
        if d == 0. {
            edge.push((a, None));
        }
        if d * e < 0. {
            let mut v = blend(a, b, d / (d - e));
            v.p.y = mark.y;
            edge.push((v, Some((a, b))));
        }
    }
    edge.sort_by(|a, b| a.0.p.x.total_cmp(&b.0.p.x));
    let &[(left, start), (right, end)] = edge.as_slice() else { return false };
    let span = right.p.x - left.p.x;
    if span <= 1e-6 || right.p.x <= mark.x - half || left.p.x >= mark.x + half {
        return false;
    }
    let mid = (left.p.x.max(mark.x - half) + right.p.x.min(mark.x + half)) * 0.5;
    let z = left.p.z + (right.p.z - left.p.z) * (mid - left.p.x) / span;
    if mouth.part.hit(Vec2::new(mid, mark.y)).is_none_or(|v| v.p.z - z > 0.01 * mouth.width) {
        return false;
    }
    // Even a single large triangle across the face needs enough points for a round O.
    let along = |x: f32| {
        let mut v = blend(left, right, (x - left.p.x) / span);
        v.p.x = x;
        v.p.y = mark.y;
        v
    };
    // At a corner that ends inside this triangle, keep its outer edge whole.
    // A new point there would move differently from the neighbouring face.
    let mut tip = |v: Vertex, edge: Option<(Vertex, Vertex)>, x: f32| {
        if let Some((a, b)) = edge
            && (v.p.x - mark.x).abs() > half
        {
            let corner = along(x);
            let triangle =
                [a, b, corner].map(|p| patch.push(smooth(p, mouth), mouth, if p.p.y > mark.y { 5 } else { 0 }));
            patch.triangles.push(triangle);
            corner
        } else {
            v
        }
    };
    let a_tip = tip(left, start, mark.x - half);
    let b_tip = tip(right, end, mark.x + half);
    let mut line = vec![a_tip];
    for i in -16..=16 {
        let x = mark.x + i as f32 * half / 16.;
        if x > a_tip.p.x + 1e-5 && x < b_tip.p.x - 1e-5 {
            line.push(along(x));
        }
    }
    line.push(b_tip);
    for v in &mut line {
        *v = smooth(*v, mouth);
    }
    for upper in [true, false] {
        let bank = if upper { 5 } else { 0 };
        let on = |v: Vertex| if upper { v.p.y > mark.y } else { v.p.y < mark.y };
        let Some(start) = (0..3).find(|&i| on(t[i]) && !on(t[(i + 2) % 3])) else { continue };
        let other = (start..start + 3).map(|i| t[i % 3]).take_while(|v| on(*v)).map(|v| smooth(v, mouth));
        if upper {
            inside.inside(&line, mouth);
        }
        // In drawing space, the original winding tells which way around the lip to go.
        let front = (b - a).cross(c - a).z > 0.;
        if upper != front {
            line.reverse();
        }
        let mut polygon: Vec<_> = line.iter().copied().chain(other).map(|v| patch.push(v, mouth, bank)).collect();
        polygon.rotate_right(1);
        for j in 2..polygon.len() {
            patch.triangles.push([polygon[0], polygon[j - 1], polygon[j]]);
        }
        if upper != front {
            line.reverse();
        }
    }
    true
}

// Where a painted mouth will be cut, span the old crease with the skin just
// above and below. Multiple vertices at a texture seam get the same position.
fn smooth(mut v: Vertex, mouth: &Mouth) -> Vertex {
    if !mouth.painted {
        return v;
    }
    let q = (v.p - mouth.at) / f64::from(mouth.width);
    if q.x.abs() <= 0.60 && (-0.16..=0.15).contains(&q.y) && q.z.abs() < 0.3 {
        let side = |y| mouth.part.hit(Vec2::new(v.p.x, mouth.at.y + y * mouth.width));
        if let (Some(a), Some(b)) = (side(-0.16), side(0.15)) {
            let t = f64::from((q.y + 0.16) / 0.31);
            v.p.z = a.p.lerp(b.p, t).z;
            v.n = a.n.lerp(b.n, t).normalized();
            v.uv = a.uv.lerp(b.uv, t);
            v.color = a.color.lerp(b.color, t);
        }
    }
    v
}

fn skin(part: &Part, mouth: &Mouth, inside: &mut Patch) -> Patch {
    let mut patch = Patch::default();
    let mut indices = vec![[None; 2]; part.vertices.len()];
    for t in &part.triangles {
        if part.surface == mouth.part.surface && split(&mut patch, inside, mouth, t.map(|i| part.vertices[i as usize]))
        {
            continue;
        }
        let triangle = t.map(|i| {
            let v = part.vertices[i as usize];
            let upper = v.p.y > mouth.at.y
                || (v.p.y == mouth.at.y && t.iter().any(|&j| part.vertices[j as usize].p.y > mouth.at.y));
            *indices[i as usize][usize::from(upper)].get_or_insert_with(|| {
                let v = if part.surface == mouth.part.surface { smooth(v, mouth) } else { v };
                patch.push(v, mouth, if upper { 5 } else { 0 })
            })
        });
        patch.triangles.push(triangle);
    }
    patch
}

pub fn add(file: &mut File, head: &Head, mouth: &Mouth) -> Result<()> {
    let eyes =
        mouth.eyes.ok_or_else(|| Fault::new("cut needs the eyes for blinks").fix("add --eyes X,Y X,Y from --look"))?;
    // Keep each blink on the mesh actually picked, even on a figure with
    // separate eyeballs. Each of the twenty names occurs exactly once.
    let mut targets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    targets.insert(mouth.part.mesh, (0..18).collect());
    targets.entry(eyes[1].mesh).or_default().push(18);
    targets.entry(eyes[0].mesh).or_default().push(19);
    for (mesh, controls) in targets {
        add_mesh(file, head, mouth, mesh, &controls, eyes)?;
    }
    Ok(())
}

fn add_mesh(
    file: &mut File,
    head: &Head,
    mouth: &Mouth,
    mesh: usize,
    controls: &[usize],
    eyes: [Eye; 2],
) -> Result<()> {
    let source = &file.root["meshes"][mesh];
    let unsupported = || {
        Fault::new(format!(
            "cut needs an unshared triangle mesh without other shapes or levels of detail at mesh {mesh}"
        ))
        .fix("use --way cards, or run tidy first")
    };
    let primitives = source["primitives"].as_array().ok_or_else(unsupported)?;
    let parts: Vec<_> = head.parts.iter().filter(|p| p.mesh == mesh).collect();
    if primitives.len() != parts.len() {
        return Err(unsupported());
    }
    for p in primitives {
        if p["targets"].as_array().is_some_and(|v| !v.is_empty())
            || !p["extras"]["lods"].is_null()
            || !p["extensions"].is_null()
        {
            return Err(unsupported());
        }
        let known = ["POSITION", "NORMAL", "TEXCOORD_0", "COLOR_0", "JOINTS_0", "WEIGHTS_0"];
        let attributes = p["attributes"].as_object().ok_or_else(unsupported)?;
        if let Some(name) = attributes.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(Fault::new(format!("cut cannot interpolate `{name}` on new lip vertices"))
                .fix("use --way cards to keep the original mesh"));
        }
    }
    let mut inside = Patch::default();
    let mut made = Vec::new();
    for part in parts {
        let part = blink::refine(part, eyes);
        let face = if mesh == mouth.part.mesh {
            skin(&part, mouth, &mut inside)
        } else {
            let mut patch = Patch::default();
            for &i in controls {
                patch.offsets[i] = part.vertices.iter().map(|v| move_by(mouth, v.p, 0, NAMES[i])).collect();
            }
            patch.vertices = part.vertices.clone();
            patch.triangles = part.triangles.clone();
            patch
        };
        let mut primitive = face.surface(file, &part, part.material, controls)?;
        let extras = &file.root["meshes"][mesh]["primitives"][part.surface]["extras"];
        if !extras.is_null() {
            primitive["extras"] = extras.clone();
        }
        made.push(primitive);
    }
    if mesh == mouth.part.mesh {
        if inside.triangles.is_empty() {
            return Err(Fault::new("no lip line crosses the mesh here").fix("move --mouth or use --way cards"));
        }
        let material = file.mouth_material()?;
        made.push(inside.surface(file, mouth.part, Some(material), controls)?);
    }
    let m = &mut file.root["meshes"][mesh];
    m["primitives"] = Value::Array(made);
    if !m["extras"].is_null() && !m["extras"].is_object() {
        return Err(unsupported());
    }
    m["extras"]["targetNames"] = json!(controls.iter().map(|&i| NAMES[i]).collect::<Vec<_>>());
    Ok(())
}
