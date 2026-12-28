//! Pack adjacent pages of one material in one allocation. Decode pages
//! separately, with a fixed number in flight regardless of model size.
use super::{Attributes, Part, Triangles, coalesce};
use crate::{Mesh, PageRange};
use agentengine_assets::{Assets, PageInfo, Piece};
use agentengine_core::{Fault, Result, jobs};
use agentengine_gpu::{Gpu, wgpu::*};
use std::collections::VecDeque;
use std::sync::{Arc, mpsc::TryRecvError};

const AHEAD: usize = 8;
const POSITION: usize = size_of::<[f32; 3]>();
const REST: usize = size_of::<Attributes>();
const INDEX: usize = size_of::<u32>();

impl PageRange {
    pub(super) fn bytes(&self) -> u64 {
        u64::from(self.vertices) * (POSITION + REST) as u64 + u64::from(self.indices) * INDEX as u64
    }

    fn output(&self, device: &Device) -> Option<coalesce::Size> {
        if !self.join || self.bytes() > device.limits().max_storage_buffer_binding_size {
            return None;
        }
        let size = coalesce::Size {
            capacity: self.pages.iter().map(|p| p.original).sum(),
            count: self.pages.iter().map(|p| p.pieces).sum(),
        };
        size.fits(device).then_some(size)
    }

    pub(super) fn resident(&self, device: &Device) -> u64 {
        self.bytes() + self.output(device).map_or(0, |size| size.bytes())
    }

    fn check(&self, device: &Device) -> Result<()> {
        if self.bytes() > device.limits().max_buffer_size {
            return Err(Fault::new(format!("The pages of `{}` need {} bytes in one buffer", self.file, self.bytes()))
                .fix("Choose a shorter range of pages for each mesh"));
        }
        Ok(())
    }
}

/// All levels on a page use the same base vertex. Level ranges are
/// relative to its first index, even after transfer into a larger buffer.
pub(super) struct Section {
    pub start: u32,
    pub base: i32,
    pub pieces: Vec<Piece>,
}

struct Data {
    positions: Vec<u8>,
    attributes: Vec<Attributes>,
    indices: Vec<u32>,
    pieces: Vec<Piece>,
}

impl Data {
    fn read(assets: &Assets, name: &str, info: &PageInfo) -> Result<Self> {
        let page = info.load(assets, name)?;
        let model = &page.streams;
        // Cooked directions and colors have the GPU's exact representation.
        // Keep their bits at boundaries shared with a neighbouring page.
        let normals = model.normals().as_chunks::<4>().0;
        let tangents = model.tangents().as_chunks::<4>().0;
        let attributes = model
            .attributes()
            .chunks_exact(model.attribute_stride())
            .enumerate()
            .map(|(i, value)| {
                let read = |offset| bytemuck::pod_read_unaligned(&value[offset..offset + 8]);
                Attributes {
                    normal: bytemuck::pod_read_unaligned(&normals[i]),
                    tangent: tangents.get(i).map_or_else(
                        || super::packing::tangent(agentengine_core::Vec3::RIGHT, 1.),
                        |v| bytemuck::pod_read_unaligned(v),
                    ),
                    color: [value[0], value[1], value[2], value[3]],
                    uv: read(4),
                    uv2: if model.uv2 { read(12) } else { [0.; 2] },
                }
            })
            .collect();
        let mut indices = model.corners(0, model.indices);
        // Match the provoking vertex used by ordinary surfaces.
        for triangle in indices.chunks_exact_mut(3) {
            triangle.rotate_right(1);
        }
        Ok(Self { positions: model.positions().to_vec(), attributes, indices, pieces: page.pieces.clone() })
    }

    fn slices(&self) -> [&[u8]; 3] {
        [&self.positions, bytemuck::cast_slice(&self.attributes), bytemuck::cast_slice(&self.indices)]
    }
}

#[derive(Default)]
struct Layout {
    vertices: u32,
    indices: u32,
    sections: Vec<Section>,
}

impl Layout {
    fn offsets(&self, source: &PageRange) -> [usize; 3] {
        let before = self.vertices as usize;
        let count = source.vertices as usize;
        [before * POSITION, count * POSITION + before * REST, count * (POSITION + REST) + self.indices as usize * INDEX]
    }

    fn append(&mut self, page: Data) {
        self.sections.push(Section { start: self.indices, base: self.vertices as i32, pieces: page.pieces });
        self.vertices += page.attributes.len() as u32;
        self.indices += page.indices.len() as u32;
    }

    fn part(self, device: &Device, source: &PageRange, geometry: Buffer) -> Arc<Part> {
        let count = u64::from(self.vertices);
        Arc::new(Part {
            geometry,
            attributes: count * POSITION as u64,
            indices: count * (POSITION + REST) as u64,
            base_vertex: 0,
            triangles: Triangles::default(),
            lods: Vec::new(),
            sections: self.sections,
            output: source.output(device).map(|size| size.allocate(device)),
            figure: None,
        })
    }
}

fn buffer(device: &Device, source: &PageRange, mapped: bool) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("geometry pages"),
        size: source.bytes(),
        usage: BufferUsages::VERTEX | BufferUsages::INDEX | BufferUsages::COPY_DST | BufferUsages::STORAGE,
        mapped_at_creation: mapped,
    })
}

/// An explicit load without a cell queue, including renderer warmup.
pub(super) fn immediate(device: &Device, source: &PageRange) -> Result<Arc<Part>> {
    source.check(device)?;
    let target = buffer(device, source, true);
    let mut layout = Layout::default();
    {
        let mut bytes = target.get_mapped_range_mut(..).map_err(|e| {
            Fault::new(format!("Cannot write geometry for `{}`: {e}", source.file))
                .fix("Choose a shorter range of pages for each mesh")
        })?;
        for group in source.pages.chunks(AHEAD) {
            for page in jobs::map(group, |info| Data::read(&source.assets, &source.file, info)) {
                let page = page?;
                for (data, at) in page.slices().into_iter().zip(layout.offsets(source)) {
                    bytes.slice(at..at + data.len()).copy_from_slice(data);
                }
                layout.append(page);
            }
        }
    }
    target.unmap();
    Ok(layout.part(device, source, target))
}

pub(super) struct Upload {
    pub mesh: Mesh,
    tasks: VecDeque<jobs::Pending<Result<Data>>>,
    page: Option<Data>,
    offset: usize,
    target: Option<Buffer>,
    layout: Layout,
    resident: usize,
    pub geometry: Option<Arc<Part>>,
}

impl Upload {
    pub fn new(mesh: Mesh, gpu: &Gpu) -> Result<Self> {
        let source = mesh.pages().expect("paged mesh");
        source.check(&gpu.device)?;
        let resident = source.resident(&gpu.device) as usize;
        let mut upload = Self {
            resident,
            mesh,
            tasks: VecDeque::new(),
            page: None,
            offset: 0,
            target: None,
            layout: Layout::default(),
            geometry: None,
        };
        upload.start();
        Ok(upload)
    }

    fn start(&mut self) {
        let source = self.mesh.pages().expect("paged mesh");
        let next = self.layout.sections.len() + self.tasks.len();
        for info in source.pages.iter().skip(next).take(AHEAD - self.tasks.len()) {
            let (assets, name, info) = (source.assets.clone(), source.file.clone(), info.clone());
            self.tasks.push_back(jobs::Pending::spawn(move || Data::read(&assets, &name, &info)));
        }
    }

    fn collect(&mut self, exact: bool) -> Result<bool> {
        if self.page.is_some() {
            return Ok(true);
        }
        let task = self.tasks.pop_front().expect("unwritten page");
        let done = if exact {
            task.collect()
        } else {
            match task.try_collect() {
                Ok(value) => Some(value),
                Err(TryRecvError::Empty) => {
                    self.tasks.push_front(task);
                    return Ok(false);
                }
                Err(TryRecvError::Disconnected) => None,
            }
        };
        self.page = Some(done.ok_or_else(|| {
            Fault::new("The geometry page worker stopped").fix("Check the cooked model and reload its cell")
        })??);
        Ok(true)
    }

    pub fn finish(&mut self, exact: bool) -> Result<Option<usize>> {
        Ok(self.collect(exact)?.then_some(self.resident))
    }

    pub fn write(&mut self, gpu: &Gpu, mut available: usize, exact: bool) -> Result<(u64, bool)> {
        let before = available;
        while available > 0 && self.collect(exact)? {
            let source = self.mesh.pages().expect("paged mesh");
            let target = self.target.get_or_insert_with(|| buffer(&gpu.device, source, false));
            let page = self.page.as_ref().expect("collected");
            let mut skip = self.offset;
            for (slice, at) in page.slices().into_iter().zip(self.layout.offsets(source)) {
                if skip >= slice.len() {
                    skip -= slice.len();
                    continue;
                }
                let count = available.min(slice.len() - skip);
                if count != 0 {
                    gpu.queue.write_buffer(target, (at + skip) as u64, &slice[skip..skip + count]);
                    available -= count;
                    self.offset += count;
                }
                if skip + count < slice.len() {
                    return Ok(((before - available) as u64, false));
                }
                skip = 0;
            }
            self.offset = 0;
            self.layout.append(self.page.take().expect("written"));
            if self.layout.sections.len() == source.pages.len() {
                let target = self.target.take().expect("allocated");
                self.geometry = Some(std::mem::take(&mut self.layout).part(&gpu.device, source, target));
                return Ok(((before - available) as u64, true));
            }
            self.start();
        }
        Ok(((before - available) as u64, false))
    }
}
