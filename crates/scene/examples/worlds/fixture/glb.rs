//! Write indexed grids as one glTF 2.0 primitive. Each grid has its own UVs and smooth normals.
use agentengine_core::Vec3;
use agentengine_reflect::json;
use std::io::{self, Write};

pub(super) struct Grid {
    pub cols: usize,
    pub rows: usize,
    color: [u8; 3],
    pub point: Box<dyn Fn(f32, f32) -> Vec3>,
}

impl Grid {
    pub fn new(cols: usize, rows: usize, color: [u8; 3], point: impl Fn(f32, f32) -> Vec3 + 'static) -> Self {
        Self { cols, rows, color, point: Box::new(point) }
    }

    pub fn triangles(&self) -> usize {
        self.cols * self.rows * 2
    }

    fn vertices(&self) -> usize {
        (self.cols + 1) * (self.rows + 1)
    }

    fn sample(&self, bytes: &mut Vec<u8>, min: &mut Vec3, max: &mut Vec3) {
        let uv = |i: usize, j: usize| [i as f32 / self.cols as f32, j as f32 / self.rows as f32];
        let mut points = Vec::with_capacity(self.vertices());
        for j in 0..=self.rows {
            for i in 0..=self.cols {
                let [u, v] = uv(i, j);
                let p = (self.point)(u, v);
                *min = min.min(p);
                *max = max.max(p);
                points.push(p);
            }
        }
        let at = |i, j| points[j * (self.cols + 1) + i];
        for j in 0..=self.rows {
            for i in 0..=self.cols {
                let du = at((i + 1).min(self.cols), j) - at(i.saturating_sub(1), j);
                let dv = at(i, (j + 1).min(self.rows)) - at(i, j.saturating_sub(1));
                let normal = du.cross(dv).normalized();
                bytes.extend_from_slice(at(i, j).to_array().map(f32::to_le_bytes).as_flattened());
                bytes.extend_from_slice(normal.to_array().map(f32::to_le_bytes).as_flattened());
                bytes.extend_from_slice(uv(i, j).map(f32::to_le_bytes).as_flattened());
                bytes.extend_from_slice(&self.color);
                bytes.push(255);
            }
        }
    }
}

pub(super) fn write(grids: &[Grid], mut out: impl Write) -> io::Result<()> {
    const STRIDE: usize = 36;
    let count: usize = grids.iter().map(Grid::vertices).sum();
    let indices = grids.iter().map(Grid::triangles).sum::<usize>() * 3;
    let mut bytes = Vec::with_capacity(count * STRIDE);
    let (mut min, mut max) = (Vec3::INF, -Vec3::INF);
    for grid in grids {
        grid.sample(&mut bytes, &mut min, &mut max);
    }
    let size = bytes.len() + indices * 4;
    let mut text = json!({
        "asset": {"version": "2.0"},
        "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2, "COLOR_0": 3}, "indices": 4, "material": 0
        }]}],
        "materials": [{"pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 0.8}}],
        "buffers": [{"byteLength": size}],
        "bufferViews": [
            {"buffer": 0, "byteLength": bytes.len(), "byteStride": STRIDE, "target": 34962},
            {"buffer": 0, "byteOffset": bytes.len(), "byteLength": indices * 4, "target": 34963}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "type": "VEC3", "count": count, "min": min.to_array(), "max": max.to_array()},
            {"bufferView": 0, "byteOffset": 12, "componentType": 5126, "type": "VEC3", "count": count},
            {"bufferView": 0, "byteOffset": 24, "componentType": 5126, "type": "VEC2", "count": count},
            {"bufferView": 0, "byteOffset": 32, "componentType": 5121, "type": "VEC4", "count": count, "normalized": true},
            {"bufferView": 1, "componentType": 5125, "type": "SCALAR", "count": indices}
        ]
    }).to_string();
    while !text.len().is_multiple_of(4) {
        text.push(' ');
    }
    let word = |n: usize| (n as u32).to_le_bytes();
    out.write_all(b"glTF")?;
    out.write_all(&word(2))?;
    out.write_all(&word(12 + 8 + text.len() + 8 + size))?;
    out.write_all(&word(text.len()))?;
    out.write_all(b"JSON")?;
    out.write_all(text.as_bytes())?;
    out.write_all(&word(size))?;
    out.write_all(b"BIN\0")?;
    out.write_all(&bytes)?;

    // Reuse the vertex buffer for one row of counterclockwise triangles at a time.
    let mut first = 0;
    for grid in grids {
        let width = grid.cols + 1;
        for j in 0..grid.rows {
            bytes.clear();
            for i in 0..grid.cols {
                let a = first + j * width + i;
                let b = a + width;
                bytes.extend_from_slice([a, a + 1, b, b, a + 1, b + 1].map(word).as_flattened());
            }
            out.write_all(&bytes)?;
        }
        first += grid.vertices();
    }
    Ok(())
}
