//! Give each eyelid room to close on a coarse mesh. Subdivide only where
//! the eye mark has no nearby vertices above or below it.
use super::{blend, fade};
use crate::head::{Part, weights};
use crate::mouth::Eye;
use agentengine_core::{Vec2, Vec3};
use std::borrow::Cow;

pub fn offset(eye: Eye, p: Vec3) -> Vec3 {
    let d = p - eye.at;
    let amount = fade(((d.length() as f32 / eye.radius - 0.60) / 0.75).max(0.));
    Vec3::new(0., -0.94 * d.y * amount, 0.)
}

pub fn refine(part: &Part, eyes: [Eye; 2]) -> Cow<'_, Part> {
    let mut result = Cow::Borrowed(part);
    for eye in eyes {
        if part.mesh != eye.mesh || part.surface != eye.surface {
            continue;
        }
        for side in [-1., 1.] {
            if part.vertices.iter().any(|v| offset(eye, v.p).y * side < -0.03 * eye.radius) {
                continue;
            }
            for x in [-0.48, 0., 0.48] {
                let at = Vec2::new(eye.at.x + x * eye.radius, eye.at.y + side * eye.radius * 0.45);
                if let Some(v) = part.hit(at)
                    && (v.p.z - eye.at.z).abs() < eye.radius
                {
                    insert(result.to_mut(), at, v.p);
                }
            }
        }
    }
    result
}

// Split a triangle into three, or both triangles at a shared edge into two.
// Interpolate the skin along with the UVs so that a blink follows the head.
fn insert(part: &mut Part, at: Vec2, point: Vec3) {
    for t in std::mem::take(&mut part.triangles) {
        let tri = t.map(|i| part.vertices[i as usize]);
        let Some(w) = weights(tri.map(|v| v.p), at) else {
            part.triangles.push(t);
            continue;
        };
        let [a, b, c] = tri;
        if w.iter().any(|&s| s >= 1. - 1e-5)
            || !part.visible(tri)
            || (a.p.z * w[0] as f32 + b.p.z * w[1] as f32 + c.p.z * w[2] as f32 - point.z).abs() > 1e-4
        {
            part.triangles.push(t);
            continue;
        }
        let edge = blend(a, b, (w[1] / (w[0] + w[1])).clamp(0., 1.) as f32);
        let mut v = blend(edge, c, w[2].max(0.) as f32);
        v.p = point;
        let k = part.vertices.len() as u32;
        part.vertices.push(v);
        for j in 0..3 {
            if w[(j + 2) % 3] > 1e-5 {
                part.triangles.push([t[j], t[(j + 1) % 3], k]);
            }
        }
    }
}
