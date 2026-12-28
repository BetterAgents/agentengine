//! Prepare CPU bytes away from the device. A draw cannot obtain a buffer until its final write.
use super::super::*;
use crate::Mesh;
use std::sync::mpsc::TryRecvError;

struct SurfaceBytes {
    positions: Vec<[f32; 3]>,
    attributes: Vec<Attributes>,
    indices: Vec<u32>,
    full: Triangles,
    lods: Vec<Lod>,
}
impl SurfaceBytes {
    fn new(mut part: Loaded) -> Self {
        let (full, lods, indices) = part.ranges();
        Self { positions: part.positions, attributes: part.rest, indices, full, lods }
    }
    fn slices(&self) -> [&[u8]; 3] {
        [
            bytemuck::cast_slice(&self.positions),
            bytemuck::cast_slice(&self.attributes),
            bytemuck::cast_slice(&self.indices),
        ]
    }
    fn size(&self) -> usize {
        self.slices().iter().map(|s| s.len()).sum()
    }
}

enum Prepared {
    Mesh(SurfaceBytes),
    Copies(Vec<Instance>, [f64; 6]),
}

pub(super) struct Upload {
    task: Option<jobs::Pending<Result<Prepared>>>,
    prepared: Option<Prepared>,
    target: Option<Buffer>,
    pub geometry: Option<Arc<Part>>,
    pub rows: Option<Arc<super::Group>>,
}

impl Upload {
    fn start(work: impl FnOnce() -> Result<Prepared> + Send + 'static) -> Self {
        Self { task: Some(jobs::Pending::spawn(work)), prepared: None, target: None, geometry: None, rows: None }
    }
    pub fn mesh(mesh: Mesh, surface: usize) -> Self {
        Self::start(move || Ok(Prepared::Mesh(SurfaceBytes::new(load(&mesh.surfaces()[surface], true)?))))
    }
    pub fn copies(mesh: Mesh, items: Arc<Vec<crate::Instance>>) -> Self {
        Self::start(move || {
            let bounds = super::super::super::batch::multimesh_bounds(&mesh, &items);
            Ok(Prepared::Copies(copies(Pose::default(), &items).collect(), bounds))
        })
    }
    pub fn finish(&mut self, gpu: &Gpu, wait: bool) -> Result<Option<usize>> {
        let Some(task) = self.task.take() else { return Ok(None) };
        let stopped = || Fault::new("Cell worker stopped").fix("Retry the cell or check its mesh and copies");
        let prepared = if wait {
            task.collect().ok_or_else(stopped)??
        } else {
            match task.try_collect() {
                Ok(data) => data?,
                Err(TryRecvError::Empty) => {
                    self.task = Some(task);
                    return Ok(None);
                }
                Err(TryRecvError::Disconnected) => return Err(stopped()),
            }
        };
        let bytes = match &prepared {
            Prepared::Mesh(m) => m.size(),
            Prepared::Copies(rows, _) => size_of_val(&**rows),
        };
        if bytes as u64 > gpu.device.limits().max_buffer_size {
            return Err(Fault::new("The cell buffer exceeds the device limit").fix("Split the mesh or set of copies"));
        }
        self.prepared = Some(prepared);
        Ok(Some(bytes))
    }

    pub fn write(&mut self, gpu: &Gpu, range: Range<usize>, size: usize) -> Result<()> {
        let prepared = self.prepared.as_ref().ok_or_else(|| {
            Fault::new("Missing prepared cell bytes").fix("Wait for cell preparation before the first copy")
        })?;
        let usage = match prepared {
            Prepared::Mesh(_) => BufferUsages::VERTEX | BufferUsages::INDEX,
            Prepared::Copies(..) => BufferUsages::COPY_SRC,
        };
        let buffer = self.target.get_or_insert_with(|| {
            gpu.device.create_buffer(&BufferDescriptor {
                label: Some("cell"),
                size: size as u64,
                usage: usage | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let slices = match prepared {
            Prepared::Mesh(m) => m.slices(),
            Prepared::Copies(rows, _) => [bytemuck::cast_slice(rows), &[], &[]],
        };
        let mut offset = 0;
        for data in slices {
            let start = range.start.max(offset);
            let end = range.end.min(offset + data.len());
            if start < end {
                gpu.queue.write_buffer(buffer, start as u64, &data[start - offset..end - offset]);
            }
            offset += data.len();
        }
        if range.end == size {
            let geometry = self.target.take().expect("allocated");
            match self.prepared.take().expect("prepared") {
                Prepared::Mesh(m) => {
                    let attributes = size_of_val(&*m.positions) as u64;
                    let indices = attributes + size_of_val(&*m.attributes) as u64;
                    self.geometry = Some(Arc::new(Part {
                        geometry,
                        attributes,
                        indices,
                        base_vertex: 0,
                        triangles: m.full,
                        lods: m.lods,
                        #[cfg(feature = "models")]
                        sections: Vec::new(),
                        #[cfg(feature = "models")]
                        output: None,
                        figure: None,
                    }));
                }
                Prepared::Copies(_, bounds) => self.rows = Some(Arc::new(super::Group { buffer: geometry, bounds })),
            }
        }
        Ok(())
    }
}
