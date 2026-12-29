//! Put the model in the space of the drawing. X goes right, Y up, Z towards the eye.
//! Keep the way back to each mesh, including the skin at the rest pose.
use agentengine_animation::Rig;
use agentengine_assets::{Format, Gltf, Model};
use agentengine_core::{Basis, Fault, Result, Transform3D, Vec2, Vec3, Vec4};

pub const SIZE: f32 = 24.0;
pub const CENTRE: Vec3 = Vec3::new(12., 12., 0.);

#[derive(Clone, Copy, Default, Debug)]
pub struct Vertex {
    pub p: Vec3,
    pub n: Vec3,
    pub uv: Vec2,
    pub color: Vec4,
    pub joints: [(u16, f32); 4],
}

#[derive(Clone)]
pub struct Part {
    pub node: usize,
    pub mesh: usize,
    pub surface: usize,
    pub material: Option<usize>,
    double_sided: bool,
    pub vertices: Vec<Vertex>,
    /// Counter-clockwise, as in the file.
    pub triangles: Vec<[u32; 3]>,
    pub space: Space,
}

#[derive(Clone)]
pub struct Space {
    pub whole: Transform3D,
    pub bones: Vec<Transform3D>,
}

impl Space {
    pub fn at(&self, vertex: &Vertex) -> Transform3D {
        if self.bones.is_empty() || vertex.joints[0].1 == 0. {
            return self.whole;
        }
        let mut sum = Transform3D::IDENTITY * 0.;
        for &(joint, weight) in &vertex.joints {
            let place = self.bones[usize::from(joint)] * f64::from(weight);
            sum.origin += place.origin;
            for i in 0..3 {
                sum.basis.rows[i] += place.basis.rows[i];
            }
        }
        sum
    }
}

pub struct Head {
    pub parts: Vec<Part>,
    pub grid: Transform3D,
    pub bone: Option<usize>,
}

impl Head {
    pub fn new(model: &Model, rig: &Rig, name: Option<&str>) -> Result<Self> {
        let skeleton = &rig.skeleton;
        let bone = match name {
            Some(name) => Some(skeleton.find(name).ok_or_else(|| {
                Fault::new(format!("there is no head bone named `{name}`")).fix(skeleton.advice(name))
            })?),
            None => skeleton.find("head").or_else(|| skeleton.find("skull")),
        };
        let mut parts = parts(model, rig, &[])?;
        let own = |i| bone.is_none_or(|head| skeleton.is_below(i, head));
        let mut low = Vec3::INF;
        let mut high = -low;
        for part in &parts {
            let skin = model.skins.iter().find(|s| s.nodes.contains(&(part.node as u32)));
            for v in &part.vertices {
                let (j, w) = v.joints[0];
                let joint = skin.filter(|_| w > 0.).map_or(part.node, |s| s.joints[usize::from(j)] as usize);
                if own(joint) {
                    low = low.min(v.p);
                    high = high.max(v.p);
                }
            }
        }
        // Like tidy, use the nearest quarter turn. A rest pose need not be perfectly straight.
        let facing = skeleton.facing().unwrap_or(Vec3::FORWARD);
        let span = high - low;
        let (turn, width) = if facing.x.abs() > facing.z.abs() {
            let z = Vec3::new(facing.x.signum(), 0., 0.);
            (Basis { rows: [Vec3::UP.cross(z), Vec3::UP, z] }, span.z)
        } else if facing.z > 0. {
            (Basis::IDENTITY, span.x)
        } else {
            (Basis::FLIP_X * Basis::FLIP_Z, span.x)
        };
        let scale = 20. / width.max(span.y);
        if !(low.is_finite() && high.is_finite() && scale.is_finite() && scale > 0.) {
            return Err(Fault::new("the head has no visible face").fix("use --head BONE on a bone carrying the mesh"));
        }
        let basis = turn * f64::from(scale);
        let grid = Transform3D::new(basis, CENTRE - basis * ((low + high) * 0.5));
        for part in &mut parts {
            part.transform(grid);
        }
        Ok(Self { parts, grid, bone })
    }

    /// A ray at a mark. Only the front surface gets the new mouth.
    pub fn hit(&self, at: Vec2) -> Option<(&Part, Vertex)> {
        self.parts.iter().filter_map(|part| part.hit(at).map(|v| (part, v))).max_by(|a, b| a.1.p.z.total_cmp(&b.1.p.z))
    }

    pub fn mark(&self, at: Vec2, name: &str) -> Result<(&Part, Vertex)> {
        self.hit(at).ok_or_else(|| {
            Fault::new(format!("{name} at {},{} misses the model", at.x, at.y))
                .fix("read X from the left and Y from the bottom of --look")
        })
    }
}

impl Part {
    pub fn visible(&self, [a, b, c]: [Vertex; 3]) -> bool {
        self.double_sided || (b.p - a.p).cross(c.p - a.p).z > 0.
    }

    pub fn transform(&mut self, grid: Transform3D) {
        self.space.whole = grid * self.space.whole;
        for b in &mut self.space.bones {
            *b = grid * *b;
        }
        for v in &mut self.vertices {
            v.p = grid * v.p;
            v.n = (grid.basis * v.n).normalized();
        }
    }

    pub fn hit(&self, at: Vec2) -> Option<Vertex> {
        self.triangles
            .iter()
            .filter_map(|t| {
                let tri = t.map(|i| self.vertices[i as usize]);
                if !self.visible(tri) {
                    return None;
                }
                let w = weights(tri.map(|v| v.p), at)?;
                Some(interpolate(tri, w))
            })
            .max_by(|a, b| a.p.z.total_cmp(&b.p.z))
    }
}

pub fn weights([a, b, c]: [Vec3; 3], at: Vec2) -> Option<[f64; 3]> {
    let (e, f) = (b - a, c - a);
    let area = e.x * f.y - e.y * f.x;
    if area == 0. {
        return None;
    }
    let (x, y) = (at.x - a.x, at.y - a.y);
    let u = (x * f.y - y * f.x) / area;
    let v = (e.x * y - e.y * x) / area;
    let w = 1. - u - v;
    (u >= -1e-5 && v >= -1e-5 && w >= -1e-5).then_some([w.into(), u.into(), v.into()])
}

pub fn interpolate([a, b, c]: [Vertex; 3], [w, u, v]: [f64; 3]) -> Vertex {
    Vertex {
        p: a.p * w + b.p * u + c.p * v,
        n: (a.n * w + b.n * u + c.n * v).normalized(),
        uv: a.uv * w + b.uv * u + c.uv * v,
        color: a.color * w + b.color * u + c.color * v,
        joints: if w >= u && w >= v {
            a.joints
        } else if u >= v {
            b.joints
        } else {
            c.joints
        },
    }
}

pub fn parts(model: &Model, rig: &Rig, controls: &[(&str, f32)]) -> Result<Vec<Part>> {
    let shown = rig.show(&rig.skeleton.rest);
    let mut parts = Vec::new();
    for (node, item) in model.nodes.iter().enumerate().filter(|(_, n)| n.visible) {
        let Some(mesh) = item.mesh else { continue };
        let (first, whole) = model.joints_of(node as u32);
        let skin = model.skins.iter().find(|s| s.nodes.contains(&(node as u32)));
        for (surface, s) in model.meshes[mesh as usize].surfaces.iter().enumerate() {
            let mut positions = model.points(s);
            let mut normals = model.directions(s);
            if let Some(morph) = model.morph(mesh) {
                for (target, name) in morph.names.iter().enumerate() {
                    let amount = controls.iter().find(|(key, _)| *key == name).map_or(morph.weights[target], |c| c.1);
                    if amount == 0. {
                        continue;
                    }
                    for (k, (p, n)) in model.morph_offsets(morph, surface, target).into_iter().enumerate() {
                        positions[k] += p * f64::from(amount);
                        normals[k] += n * f64::from(amount);
                    }
                }
            }
            let bones =
                first.zip(skin).map_or_else(Vec::new, |(f, s)| shown.matrices[f as usize..][..s.joints.len()].to_vec());
            let space = Space { whole: shown.matrices[whole as usize], bones };
            let uv = model.uvs(s);
            let colors = model.colors(s);
            let influences = model.influences(s);
            let mut vertices = Vec::with_capacity(positions.len());
            for (i, p) in positions.into_iter().enumerate() {
                let (j, w) = influences.get(i).copied().unwrap_or_default();
                let mut v = Vertex {
                    p,
                    n: normals[i],
                    uv: uv[i],
                    color: colors[i].map(|c| f32::from(c) / 255.).into(),
                    joints: std::array::from_fn(|k| (j[k], w[k])),
                };
                let place = space.at(&v);
                v.p = place * v.p;
                v.n = (place.basis.inverse().transposed() * v.n).normalized();
                if !v.p.is_finite() || !v.n.is_finite() || !v.uv.is_finite() {
                    return Err(Fault::new(format!("invalid vertex of {}", item.name))
                        .fix("export with finite coordinates and transforms"));
                }
                vertices.push(v);
            }
            let corners = model.corners(s.first_index, s.indices);
            let triangles = corners.as_chunks::<3>().0.iter().map(|&[a, b, c]| [a, c, b]).collect();
            parts.push(Part {
                node,
                mesh: mesh as usize,
                surface,
                material: s.material.map(|m| m as usize),
                double_sided: s.material.and_then(|m| model.finishes.get(m as usize)).is_some_and(|f| f.double_sided),
                vertices,
                triangles,
                space,
            });
        }
    }
    Ok(parts)
}

pub fn paint(source: &Gltf, part: &Part, v: Vertex) -> Vec3 {
    let mut rgb = Vec3::new(v.color.x, v.color.y, v.color.z);
    if let Some(material) = part.material.and_then(|i| source.model.materials.get(i)) {
        let c = material.color;
        rgb *= Vec3::new(c.r, c.g, c.b);
        if let Some(path) = &material.image
            && let Some((_, image)) = source.images.iter().find(|(p, _)| p == path && !path.is_empty())
            && image.format == Format::Rgba8
        {
            let index = |u: f32, size: u32| ((u.rem_euclid(1.) * size as f32) as u32).min(size - 1);
            // Apply the material's UV transform only for sampling. The GLB keeps
            // both the original coordinates and the transform on its material.
            let mut uv = v.uv;
            if let Some(t) = part.material.and_then(|m| source.model.finishes.get(m)).and_then(|f| f.uv) {
                let (sin, cos) = agentengine_core::real::sincosf(t.rotation);
                let [x, y] = t.scale;
                uv = Vec2::new(
                    cos * x * v.uv.x + sin * y * v.uv.y + t.offset[0],
                    -sin * x * v.uv.x + cos * y * v.uv.y + t.offset[1],
                );
            }
            let i = index(uv.x, image.width) + index(uv.y, image.height) * image.width;
            let px = &image.level(0, 0)[i as usize * 4..];
            rgb = rgb * Vec3::new(px[0] as f32, px[1] as f32, px[2] as f32) / 255.;
        }
    }
    rgb
}
