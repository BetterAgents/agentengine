//! One immutable BLAS for all the surfaces and copies of a mesh. Primitive
//! indices also address the UVs and directions in the same triangle order.
use super::super::packing;
use crate::{Mesh, Surface};
use agentengine_core::{Fault, Result, Vec3};
use agentengine_gpu::{Gpu, Graph, Submission, initialized, wgpu::*};
use bytemuck::{Pod, Zeroable};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Face {
    uv: [[f32; 2]; 3],
    surface: u32,
    alpha: u32,
    normals: [u32; 3],
    plane: u32,
}

pub(super) struct Shape {
    // Keep the allocation whose address names this BLAS.
    pub mesh: Mesh,
    pub faces: Vec<Face>,
    pub tones: Vec<Tone>,
}

/// What a face of a mesh is painted with: the material of a surface, and the color of its corners on top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Tone {
    pub surface: usize,
    pub color: [f32; 4],
}

/// A ray knows one color for each face. Faces of one color keep it, such as those of blocks in one draw, as long as a
/// surface has not more of them. Otherwise all have the mean.
const TONES: usize = 64;

#[derive(Default)]
struct Data {
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
    faces: Vec<Face>,
    tones: Vec<Tone>,
}

fn normal(v: Vec3) -> u32 {
    bytemuck::cast(packing::normal(v))
}

fn too_large() -> Fault {
    Fault::new("A mesh exceeds the device limit for a ray acceleration structure")
        .fix("Split the mesh into smaller meshes or leave out rays")
}

/// The colors of a surface if each of its faces has one alone and there are few. `None` otherwise.
fn flat(colors: &[[u8; 4]], corners: impl Iterator<Item = usize>) -> Option<Vec<[u8; 4]>> {
    let mut all: Vec<[u8; 4]> = Vec::new();
    let mut last = [0; 4];
    for (i, corner) in corners.enumerate() {
        let own = *colors.get(corner)?;
        if i % 3 > 0 && own != last {
            return None;
        }
        if i == 0 || own != last && !all.contains(&own) {
            if all.len() == TONES {
                return None;
            }
            all.push(own);
        }
        last = own;
    }
    (!all.is_empty()).then_some(all)
}

impl Data {
    fn add(&mut self, nth: usize, surface: &Surface) -> Result<()> {
        let base = u32::try_from(self.positions.len()).map_err(|_| too_large())?;
        let count = u32::try_from(surface.positions.len()).map_err(|_| too_large())?;
        base.checked_add(count).ok_or_else(too_large)?;
        self.positions.extend(surface.positions.iter().map(|v| v.to_array()));
        let first = self.indices.len();
        if surface.indices.is_empty() {
            self.indices.extend(base..base + count);
        } else {
            self.indices.extend(surface.indices.iter().map(|i| base + i));
        }
        let colors: Vec<_> = surface.colors.iter().map(|&v| packing::color(v)).collect();
        let normals: Vec<_> = surface.normals.iter().copied().map(normal).collect();
        let row = self.tones.len() as u32;
        let flat = flat(&colors, self.indices[first..].iter().map(|i| (i - base) as usize));
        for triangle in self.indices[first..].as_chunks::<3>().0 {
            let corners = triangle.map(|i| (i - base) as usize);
            let own = flat.as_ref().and_then(|all| all.iter().position(|one| *one == colors[corners[0]]));
            let [a, b, c] = corners.map(|i| surface.positions[i]);
            // The renderer takes the clockwise side as the front.
            let plane = normal((c - a).cross(b - a).normalized());
            let wood = corners.iter().all(|&i| surface.uv2.get(i).is_some_and(|uv| uv.x <= -0.5));
            let [r, g, b] = corners.map(|i| colors.get(i).map_or(255, |c| c[3]));
            self.faces.push(Face {
                uv: corners.map(|i| surface.uv.get(i).map_or([0.; 2], |uv| uv.to_array())),
                surface: row + own.unwrap_or(0) as u32,
                alpha: u32::from_le_bytes([r, g, b, u8::from(wood)]),
                normals: corners.map(|i| normals.get(i).copied().unwrap_or(plane)),
                plane,
            });
        }
        let mean = |colors: &[[u8; 4]]| {
            std::array::from_fn(|i| {
                let sum: u64 = colors.iter().map(|color| u64::from(color[i])).sum();
                sum as f32 / (255. * colors.len() as f32)
            })
        };
        match flat {
            _ if colors.is_empty() => self.tones.push(Tone { surface: nth, color: [1.; 4] }),
            None => self.tones.push(Tone { surface: nth, color: mean(&colors) }),
            Some(all) => self.tones.extend(all.iter().map(|one| Tone { surface: nth, color: mean(&[*one]) })),
        }
        Ok(())
    }

    fn read(mesh: &Mesh) -> Result<Self> {
        let mut data = Self::default();
        #[cfg(feature = "models")]
        if mesh.is_paged() {
            // The original faces of every piece, independent of the raster LOD.
            data.add(0, &crate::models::page_surface(mesh)?)?;
            return Ok(data);
        }
        for (nth, surface) in mesh.surfaces().iter().enumerate() {
            data.add(nth, surface)?;
        }
        Ok(data)
    }
}

enum Build {
    // A command buffer that is merely dropped must never make a BLAS reusable.
    // Both keep the vertices that the GPU may still read, see `pending`.
    Recorded(Weak<()>, Submission, Buffer),
    Compacting(Arc<AtomicBool>, Buffer),
    // wgpu orders no build after this copy, on any system. Use the original until it is done.
    Copying(Blas, Arc<AtomicBool>),
    Compact,
}

pub(super) struct Geometry {
    pub shape: Arc<Shape>,
    pub blas: Blas,
    build: Build,
}

// Keep all inputs together until the combined BLAS and TLAS build.
pub(super) struct Input {
    size: BlasTriangleGeometrySizeDescriptor,
    pub positions: Buffer,
    indices: Buffer,
    blas: Blas,
}

impl Input {
    pub fn entry(&self) -> BlasBuildEntry<'_> {
        BlasBuildEntry {
            blas: &self.blas,
            geometry: BlasGeometries::TriangleGeometries(vec![BlasTriangleGeometry {
                size: &self.size,
                vertex_buffer: &self.positions,
                first_vertex: 0,
                vertex_stride: 12,
                index_buffer: Some(&self.indices),
                first_index: Some(0),
                transform_buffer: None,
                transform_buffer_offset: None,
            }]),
        }
    }
}

impl Geometry {
    pub fn usable(&self, graph: &Graph) -> bool {
        match &self.build {
            Build::Recorded(recording, receipt, _) => receipt.submitted() || recording.ptr_eq(&graph.recording()),
            _ => true,
        }
    }

    /// The vertices of a build that the GPU may not have finished. Known until
    /// the compact size arrives, which it does only after the build.
    pub fn pending(&self) -> Option<&Buffer> {
        match &self.build {
            Build::Recorded(_, _, input) | Build::Compacting(_, input) => Some(input),
            Build::Copying(..) | Build::Compact => None,
        }
    }

    pub fn new(gpu: &Gpu, graph: &mut Graph, inputs: &mut Vec<Input>, mesh: &Mesh) -> Result<Self> {
        let data = Data::read(mesh)?;
        let limits = gpu.device.limits();
        if data.faces.is_empty() || data.faces.len() > limits.max_blas_primitive_count as usize {
            return Err(too_large());
        }
        let size = BlasTriangleGeometrySizeDescriptor {
            vertex_format: VertexFormat::Float32x3,
            vertex_count: data.positions.len() as u32,
            index_format: Some(IndexFormat::Uint32),
            index_count: Some(u32::try_from(data.indices.len()).map_err(|_| too_large())?),
            // A copy with a different material can have holes. Solid copies
            // override this with FORCE_OPAQUE on their instance.
            flags: AccelerationStructureGeometryFlags::empty(),
        };
        let usage = BufferUsages::BLAS_INPUT | BufferUsages::COPY_DST;
        let positions = initialized(gpu, "ray positions", bytemuck::cast_slice(&data.positions), usage)?;
        let indices = initialized(gpu, "ray indices", bytemuck::cast_slice(&data.indices), BufferUsages::BLAS_INPUT)?;
        let blas = gpu.device.create_blas(
            &CreateBlasDescriptor {
                label: Some("ray mesh"),
                flags: AccelerationStructureFlags::PREFER_FAST_TRACE | AccelerationStructureFlags::ALLOW_COMPACTION,
                update_mode: AccelerationStructureUpdateMode::Build,
            },
            BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
        );
        gpu.check()?;
        let build = Build::Recorded(graph.recording(), graph.submission(), positions.clone());
        inputs.push(Input { size, positions, indices, blas: blas.clone() });
        let shape = Arc::new(Shape { mesh: mesh.clone(), faces: data.faces, tones: data.tones });
        Ok(Self { shape, blas, build })
    }

    /// Request the compact size only after submission. Until the result is ready
    /// every view can keep using the original, and also until the copy is done.
    /// `copied` becomes true then. No step waits for the GPU.
    pub fn compact(&mut self, gpu: &Gpu, copied: &Arc<AtomicBool>) -> Result<bool> {
        if let Build::Recorded(_, receipt, input) = &self.build
            && receipt.submitted()
        {
            let failed = Arc::new(AtomicBool::new(false));
            let result = failed.clone();
            self.blas.prepare_compaction_async(move |ready| result.store(ready.is_err(), Ordering::Release));
            self.build = Build::Compacting(failed, input.clone());
        }
        if let Build::Compacting(failed, _) = &self.build {
            if failed.load(Ordering::Acquire) {
                return Err(Fault::new("Cannot read the compact size of a ray mesh")
                    .fix("Reduce nearby geometry, update the graphics driver or leave out rays"));
            }
            if !self.blas.ready_for_compaction() {
                return Ok(false);
            }
            let compact = gpu.queue.compact_blas(&self.blas);
            gpu.check()?;
            self.build = Build::Copying(compact, copied.clone());
        }
        if let Build::Copying(compact, done) = &self.build
            && done.load(Ordering::Acquire)
        {
            self.blas = compact.clone();
            self.build = Build::Compact;
        }
        Ok(matches!(self.build, Build::Compact))
    }
}

#[test]
fn indexed_and_plain_surfaces_keep_local_uvs_and_share_one_blas_order() -> Result<()> {
    use agentengine_core::{Color, Vec2};
    let mut surface = Surface {
        positions: vec![Vec3::ZERO, Vec3::UP, Vec3::RIGHT],
        colors: vec![Color::WHITE, Color::BLACK, Color::new(0., 0., 0., 0.5)],
        uv: vec![Vec2::ZERO, Vec2::new(0., 1.), Vec2::new(1., 0.)],
        ..Default::default()
    };
    let mut data = Data::default();
    data.add(0, &surface)?;
    surface.indices = vec![2, 0, 1];
    data.add(1, &surface)?;
    assert_eq!(data.indices, [0, 1, 2, 5, 3, 4]);
    assert_eq!(data.faces[1].surface, 1);
    assert_eq!(data.faces[1].uv[0], [1., 0.]);
    assert_eq!(data.faces[1].alpha.to_le_bytes()[..3], [127, 255, 255]);
    assert_eq!(data.faces[0].plane, normal(Vec3::BACK));
    assert_eq!(size_of::<Face>(), 48);
    assert_eq!(size_of::<super::Row>(), 80);
    Ok(())
}

/// Blocks of several colors are one draw, and a mirror still shows each in its own.
#[test]
fn faces_of_one_color_keep_it_and_others_share_the_mean() -> Result<()> {
    use agentengine_core::Color;
    let (red, blue) = (Color::rgb(1., 0., 0.), Color::rgb(0., 0., 1.));
    let surface = |colors: Vec<Color>| Surface {
        positions: (0..colors.len()).map(|i| Vec3::new(i as f32, (i % 2) as f32, 0.)).collect(),
        colors,
        ..Default::default()
    };
    let mut data = Data::default();
    data.add(0, &surface(vec![]))?;
    data.add(1, &surface([[red; 3], [blue; 3], [red; 3]].concat()))?;
    data.add(2, &surface([[red; 3], [red, red, blue]].concat()))?;
    let many: Vec<_> = (0..=TONES).flat_map(|i| [Color::rgb(i as f64 / 255., 0., 0.); 3]).collect();
    data.add(3, &surface(many))?;
    assert_eq!(data.faces.iter().map(|face| face.surface).take(6).collect::<Vec<_>>(), [1, 2, 1, 3, 3, 4]);
    assert_eq!(data.tones.iter().map(|tone| tone.surface).collect::<Vec<_>>(), [0, 1, 1, 2, 3]);
    assert_eq!((data.tones[1].color, data.tones[2].color), ([1., 0., 0., 1.], [0., 0., 1., 1.]));
    assert!(data.tones[3].color[0] > 0.8 && data.tones[3].color[2] > 0.1);
    Ok(())
}
