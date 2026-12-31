//! Build into a separate command buffer. Only a complete, validated scene
//! enters the graph. No queue wait, and nothing of the picture is submitted
//! early. Only the compact copy of a mesh goes ahead of it.
use super::*;
use agentengine_gpu::initialized;
use mesh::{Face, Input};

fn too_large() -> Fault {
    Fault::new("The ray scene exceeds the device limit for a storage table")
        .fix("Use fewer triangles or materials in nearby cells, or leave out rays")
}

fn attributes(gpu: &Gpu, shapes: &[Arc<Shape>], count: usize) -> Result<Buffer> {
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("ray faces"),
        size: (count.max(1) * size_of::<Face>()) as u64,
        usage: BufferUsages::STORAGE,
        mapped_at_creation: true,
    });
    gpu.check()?;
    {
        let mut bytes = buffer.get_mapped_range_mut(..).map_err(|e| {
            Fault::new(format!("Cannot fill the ray triangle table: {e}"))
                .fix("Reduce nearby geometry or leave out rays")
        })?;
        let mut offset = 0;
        for shape in shapes {
            let source = bytemuck::cast_slice(&shape.faces);
            bytes.slice(offset..offset + source.len()).copy_from_slice(source);
            offset += source.len();
        }
    }
    buffer.unmap();
    Ok(buffer)
}

impl Cache {
    pub(super) fn build(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        source: Source<'_>,
        mut old: Option<Traced>,
        report: &mut RayReport,
        copied: &Arc<AtomicBool>,
    ) -> Result<Traced> {
        gpu.can_trace()?;
        let tools = self
            .tools
            .as_ref()
            .ok_or_else(|| {
                Fault::new("Ray queries were not prepared before drawing")
                    .fix("Load a view with rays or call Renderer::prepare_rays before finish_loading")
            })?
            .clone()?;
        let Source { batch, materials, eye, probes, overlay } = source;
        let limits = gpu.device.limits();
        let limit = most_copies(gpu);
        let storage = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) as usize;
        let chosen = select::near(batch, materials, eye, limit, report);
        let count = chosen.len();
        report.instances = count;
        let palette = Palette::prepare(gpu, batch, materials, probes, &chosen, old.as_ref().map(|o| &o.palette))?;
        report.reduced = palette.reduced;
        let mut inputs = Vec::new();
        let mut pending = Vec::new();
        let mut starts = vec![None; batch.meshes.len()];
        let mut shapes = Vec::new();
        let mut compact = Vec::new();
        for entry in &chosen {
            let at = batch.instances[entry.object].mesh;
            if starts[at].is_some() {
                continue;
            }
            let mesh = &batch.meshes[at];
            let id = mesh.key();
            let new = self.meshes.get(&id).is_none_or(|g| !g.usable(graph));
            if new {
                self.meshes.insert(id, Geometry::new(gpu, graph, &mut inputs, mesh)?);
                report.built += 1;
            }
            let geometry = self.meshes.get_mut(&id).unwrap();
            compact.push(geometry.compact(gpu, copied)?);
            if !new {
                pending.extend(geometry.pending().cloned());
            }
            starts[at] = Some(report.triangles as u32);
            report.triangles += geometry.shape.faces.len();
            if report.triangles > (storage / size_of::<Face>()).min(paint::FACE_LIMIT) {
                return Err(too_large());
            }
            shapes.push(geometry.shape.clone());
        }
        // One lookup for each mesh, because a large scene has thousands of copies.
        let meshes: Vec<_> = (starts.iter().zip(&batch.meshes))
            .map(|(start, mesh)| start.map(|first| (first, mesh.key(), &self.meshes[&mesh.key()])))
            .collect();
        let mut placements = Vec::with_capacity(count);
        let mut rows = Vec::with_capacity(count);
        let mut painter = palette.painter();
        for entry in &chosen {
            let source = &batch.instances[entry.object];
            let (first, mesh, geometry) = meshes[source.mesh].unwrap();
            let base = rows.len();
            if base >= 1 << 24 || base + geometry.shape.colors.len() > storage / size_of::<Row>() {
                return Err(too_large());
            }
            for (i, &color) in geometry.shape.colors.iter().enumerate() {
                let material = source.materials.get(i).copied().flatten();
                rows.push(painter.row(material, &entry.look, color, first));
            }
            let solid = rows[base..].iter().all(Row::solid);
            placements.push(Placement { mesh, row: base as u32, transform: entry.transform, mask: entry.mask, solid });
        }
        report.meshes = shapes.len();
        report.compacted = compact.iter().filter(|c| **c).count();
        let origin = batch.origin;
        let same_rows = old.as_ref().filter(|o| o.rows == rows);
        let revision = if let Some(o) =
            same_rows.filter(|o| o.origin == origin && o.placements == placements && o.palette.masks == palette.masks)
        {
            o.revision
        } else {
            self.revision += 1;
            self.revision
        };
        let table = if let Some(o) = same_rows {
            o.table.clone()
        } else {
            let bytes = if rows.is_empty() { &[0; size_of::<Row>()][..] } else { bytemuck::cast_slice(&rows) };
            initialized(gpu, "ray materials", bytes, BufferUsages::STORAGE)?
        };
        let faces = if let Some(o) = &old
            && shapes.iter().map(|s| s.mesh.key()).eq(o.shapes.iter().map(|s| s.mesh.key()))
        {
            o.faces.clone()
        } else {
            attributes(gpu, &shapes, report.triangles)?
        };
        report.bytes = faces.size() + table.size() + palette.bytes as u64;

        let overlay = if let Some((camera, [width, height])) = overlay {
            let overlay = match old.as_mut().and_then(|o| o.overlay.take()) {
                Some(overlay) => overlay,
                None => Overlay::new(gpu, &tools, [width, height])?,
            };
            overlay.update(gpu, camera);
            report.queries = u64::from(width) * u64::from(height);
            Some(overlay)
        } else {
            None
        };
        // Nothing has moved since a build that the card got, so its scene is still right.
        let same = |o: &Traced| {
            let faces = o.faces == faces && o.table == table;
            let built = o.built.0.submitted() && o.built.1 == compact;
            o.revision == revision && faces && built && o.overlay.is_none()
        };
        if inputs.is_empty() && overlay.is_none() && old.as_ref().is_some_and(same) {
            report.revision = revision;
            return Ok(Traced { recording: graph.recording(), ..old.unwrap() });
        }
        let reusable = old
            .as_ref()
            .filter(|o| {
                o.tlas.get().len() >= count && o.table == table && o.faces == faces && o.palette.masks == palette.masks
            })
            .map(|o| o.group.clone());
        // A slot stays right while its copy, the meshes and their storage do.
        let kept: Vec<bool> = match &old {
            Some(o) if o.tlas.get().len() >= count && inputs.is_empty() && o.faces == faces && o.built.1 == compact => {
                placements.iter().enumerate().map(|(i, p)| o.placements.get(i) == Some(p)).collect()
            }
            _ => vec![false; count],
        };
        let mut tlas = if let Some(o) = old.filter(|o| o.tlas.get().len() >= count) {
            let mut tlas = o.tlas;
            if count < o.placements.len() {
                tlas.get_mut_slice(count..o.placements.len()).unwrap().fill(None);
            }
            tlas
        } else {
            let tlas = gpu.device.create_tlas(&CreateTlasDescriptor {
                label: Some("ray scene"),
                flags: AccelerationStructureFlags::PREFER_FAST_BUILD,
                update_mode: AccelerationStructureUpdateMode::Build,
                max_instances: count.next_power_of_two().min(limit) as u32,
            });
            gpu.check()?;
            tlas
        };
        let slots = tlas.get_mut_slice(0..count).unwrap().iter_mut();
        for (((slot, p), entry), _) in slots.zip(&placements).zip(&chosen).zip(kept).filter(|(_, kept)| !kept) {
            let (.., geometry) = meshes[batch.instances[entry.object].mesh].unwrap();
            let flags = if p.solid {
                AccelerationStructureInstanceFlags::FORCE_OPAQUE
            } else {
                AccelerationStructureInstanceFlags::empty()
            };
            *slot = Some(TlasInstance::new(&geometry.blas, p.transform, p.row, p.mask, 0, flags));
        }
        let mut encoder = gpu.device.create_command_encoder(&CommandEncoderDescriptor { label: Some("ray build") });
        // Metal does not see that a TLAS reads its meshes, and wgpu places no barrier
        // there. Within one call the shared scratch memory orders the builds. For a
        // mesh of an earlier call rays would miss what the GPU has not finished.
        let new_meshes: Vec<_> = inputs.iter().map(Input::entry).collect();
        if pending.is_empty() || gpu.adapter.get_info().backend != Backend::Metal {
            encoder.build_acceleration_structures(&new_meshes, [&tlas]);
        } else {
            // Metal does see that a build reads these vertices, so clearing some waits
            // for it. The TLAS waits for its instances, copied in the same blit pass.
            // Nothing reads the vertices again.
            if !new_meshes.is_empty() {
                encoder.build_acceleration_structures(&new_meshes, None);
            }
            for input in pending.iter().chain(inputs.iter().map(|i| &i.positions)) {
                encoder.clear_buffer(input, 0, Some(4));
            }
            encoder.build_acceleration_structures(None, [&tlas]);
        }
        let group = reusable.unwrap_or_else(|| {
            gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("ray scene"),
                layout: &tools.layout,
                entries: &[
                    BindGroupEntry { binding: 0, resource: tlas.as_binding() },
                    BindGroupEntry { binding: 1, resource: table.as_entire_binding() },
                    BindGroupEntry { binding: 2, resource: faces.as_entire_binding() },
                    super::super::at(3, &palette.masks),
                ],
            })
        });
        // Metal must be told which meshes a command buffer reaches through a TLAS. wgpu does so where the
        // TLAS is bound, but not where it is built. After about a second without use the card has let go of
        // the meshes, and the new TLAS would miss them. So bind it here, with a dispatch of nothing, because
        // wgpu ignores a binding without one.
        if let Some(reach) = &tools.reach {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(reach);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(0, 0, 0);
        }
        let buffer = encoder.finish();
        gpu.check()?;
        graph.insert(gpu, buffer);
        report.revision = revision;
        Ok(Traced {
            group,
            revision,
            recording: graph.recording(),
            built: (graph.submission(), compact),
            tools,
            overlay,
            tlas,
            shapes,
            faces,
            palette,
            table,
            rows,
            origin,
            placements,
        })
    }
}
