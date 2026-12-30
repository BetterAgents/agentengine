//! FSR 2 resources belong to one view. The presented sample number chooses
//! which side to write. Cache each side with its matching motion depth.
mod kernels;
pub(super) use kernels::Kernels;
use kernels::STEPS;

use super::{Fault, Gpu, Graph, Picture, Result, Size, Sources, texture};
use crate::renderer::{at, target};
use agentengine_gpu::wgpu::{BufferUsages as B, TextureFormat::*, TextureUsages as U, *};
use sp_fidelity::{fsr2::private::Fsr2Constants, gpu::spd::ffx_spd_setup};
use std::sync::Arc;

struct History {
    vectors: TextureView,
    color: TextureView,
    locks: TextureView,
    luma: TextureView,
}

type Groups = [BindGroup; STEPS.len()];

pub(super) struct Fsr {
    kernels: Arc<Kernels>,
    size: Size,
    tiles: [u32; 2],
    tail: bool,
    constants: Buffer,
    spd: Buffer,
    counter: Buffer,
    sampler: Sampler,
    exposure: TextureView,
    auto_exposure: TextureView,
    shading: TextureView,
    mip5: TextureView,
    previous_z: TextureView,
    atomic: Option<Buffer>,
    dilated_z: TextureView,
    lock_luma: TextureView,
    masks: TextureView,
    prepared: TextureView,
    new_locks: TextureView,
    history: [History; 2],
    groups: [Option<(Sources, Groups)>; 2],
    previous_exposure: f32,
}

fn pitch(width: u32) -> u32 {
    (width * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT)
}

fn write(gpu: &Gpu, view: &TextureView, data: &[f32]) {
    let t = view.texture();
    gpu.queue.write_texture(t.as_image_copy(), bytemuck::cast_slice(data), TexelCopyBufferLayout::default(), t.size());
}

impl Fsr {
    pub(super) fn new(gpu: &Gpu, size: Size, kernels: Arc<Kernels>) -> Result<Self> {
        let limits = gpu.device.limits();
        size.check(limits.max_texture_dimension_2d)?;
        let Size { render, display } = size;
        let core = kernels.core;
        let [w, h] = render;
        let buffer = |label, size, usage| {
            gpu.device.create_buffer(&BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        let atomic = if core {
            let bytes = u64::from(pitch(w)) * u64::from(h);
            if bytes > limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) {
                return Err(Fault::new(format!("FSR 2 needs a {bytes}-byte depth buffer on this card"))
                    .fix("Reduce render_height or switch sky.upscale to off"));
            }
            Some(buffer("FSR atomic depth", bytes, B::STORAGE | B::COPY_SRC | B::COPY_DST))
        } else {
            None
        };
        let (mut tiles, mut offset, mut counts) = ([0; 2], [0; 2], [0; 2]);
        ffx_spd_setup(&mut tiles, &mut offset, &mut counts, [0, 0, w, h]);
        let spd = [counts[1], counts[0], offset[0], offset[1], w, h, 0, 0];
        let spd = agentengine_gpu::initialized(gpu, "FSR tile counts", bytemuck::cast_slice(&spd), B::UNIFORM)?;
        let exposure = texture(gpu, "FSR given exposure", [1, 1], R32Float, U::COPY_DST);
        write(gpu, &exposure, &[1.]);
        let storage = U::STORAGE_BINDING;
        let auto_exposure = if core {
            texture(gpu, "FSR exposure", [2, 1], R32Float, storage | U::COPY_DST)
        } else {
            texture(gpu, "FSR exposure", [1, 1], Rgba32Float, storage | U::COPY_DST)
        };
        let scalar = if core { Rgba16Float } else { R16Float };
        let pair = if core { Rgba16Float } else { Rg16Float };
        let image = |label, size, format| texture(gpu, label, size, format, storage);
        // Only levels 4 and 5 of the half-size pyramid are used. The level 4
        // sampler clamps to this one-mip view. Tiny pictures get a valid 1x1.
        let shading = image("FSR shading", render.map(|n| (n / 32).max(1)), scalar);
        let mip5 = image("FSR mip 5", render.map(|n| (n / 64).max(1)), scalar);
        let usage = if core { U::COPY_DST } else { U::STORAGE_ATOMIC };
        let previous_z = texture(gpu, "FSR previous depth", render, R32Uint, storage | usage);
        let history = std::array::from_fn(|_| History {
            vectors: texture(gpu, "FSR motion", render, pair, storage | U::RENDER_ATTACHMENT),
            color: texture(gpu, "FSR history", display, Rgba16Float, storage | U::COPY_SRC),
            locks: image("FSR lock status", display, pair),
            luma: image("FSR luminance", display, Rgba8Unorm),
        });
        let made = Self {
            kernels,
            size,
            tiles,
            tail: counts[1] > 6,
            constants: buffer("FSR camera", 128, B::UNIFORM | B::COPY_DST),
            spd,
            counter: buffer("FSR counter", 4, B::STORAGE),
            sampler: gpu.device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                lod_max_clamp: 0.,
                ..Default::default()
            }),
            exposure,
            auto_exposure,
            shading,
            mip5,
            previous_z,
            atomic,
            dilated_z: image("FSR dilated depth", render, R32Float),
            lock_luma: image("FSR lock light", render, scalar),
            masks: image("FSR masks", render, if core { Rgba8Unorm } else { Rg8Unorm }),
            prepared: image("FSR prepared", render, Rgba16Float),
            new_locks: image("FSR new locks", display, if core { R32Float } else { R8Unorm }),
            history,
            groups: [None, None],
            previous_exposure: 1.,
        };
        gpu.check()?;
        Ok(made)
    }

    fn groups(&self, device: &Device, input: &Sources, side: usize) -> Groups {
        let now = &self.history[side];
        let old = &self.history[1 - side];
        let make = |index: usize, entries: &[BindGroupEntry]| {
            let layout = self.kernels.steps[index].get_bind_group_layout(0);
            device.create_bind_group(&BindGroupDescriptor { label: Some(STEPS[index].0), layout: &layout, entries })
        };
        fn bound(binding: u32, buffer: &Buffer) -> BindGroupEntry<'_> {
            BindGroupEntry { binding, resource: buffer.as_entire_binding() }
        }
        let camera = || bound(128, &self.constants);
        let sampler = || BindGroupEntry { binding: 193, resource: BindingResource::Sampler(&self.sampler) };
        let atomic = match &self.atomic {
            Some(buffer) => bound(64, buffer),
            None => at(64, &self.previous_z),
        };
        // Slots 0.. are sampled inputs, 64.. storage, 128.. constants. Only
        // the tiles write mip 4, and the tail reads mip 5 in a separate pass.
        [
            make(
                0,
                &[
                    at(0, &input.color),
                    bound(64, &self.counter),
                    at(65, &self.shading),
                    at(66, &self.mip5),
                    at(67, &self.auto_exposure),
                    camera(),
                    bound(129, &self.spd),
                    sampler(),
                ],
            ),
            make(
                1,
                &[
                    at(0, &input.color),
                    bound(64, &self.counter),
                    at(66, &self.mip5),
                    at(67, &self.auto_exposure),
                    camera(),
                    bound(129, &self.spd),
                    sampler(),
                ],
            ),
            make(
                2,
                &[
                    at(0, &input.vectors),
                    at(1, &input.depth),
                    at(2, &input.color),
                    at(3, &self.exposure),
                    atomic,
                    at(65, &now.vectors),
                    at(66, &self.dilated_z),
                    at(67, &self.lock_luma),
                    camera(),
                ],
            ),
            make(
                3,
                &[
                    at(0, &self.previous_z),
                    at(1, &now.vectors),
                    at(2, &self.dilated_z),
                    at(3, &input.reactive),
                    // This one shortens the life of a lock on a thin line. A surface
                    // that comes into sight must not, or rails never settle.
                    at(4, &input.blend),
                    at(5, &old.vectors),
                    at(6, &input.vectors),
                    at(7, &input.color),
                    at(9, &self.exposure),
                    at(64, &self.masks),
                    at(65, &self.prepared),
                    camera(),
                    sampler(),
                ],
            ),
            make(4, &[at(0, &self.lock_luma), at(64, &self.new_locks), at(65, &self.previous_z), camera()]),
            make(
                5,
                &[
                    at(0, &self.exposure),
                    at(1, &self.masks),
                    at(2, &now.vectors),
                    at(3, &old.color),
                    at(4, &old.locks),
                    at(5, &self.prepared),
                    at(8, &self.shading),
                    at(10, &old.luma),
                    at(64, &now.color),
                    at(65, &now.locks),
                    at(67, &self.new_locks),
                    at(68, &now.luma),
                    camera(),
                    sampler(),
                ],
            ),
        ]
    }

    fn upload(&self, gpu: &Gpu, picture: &Picture<'_>) {
        let Size { render, display } = self.size;
        let mut words = Fsr2Constants {
            render_size: render.map(|n| n as i32),
            max_render_size: render.map(|n| n as i32),
            display_size: display.map(|n| n as i32),
            input_color_resource_dimensions: render.map(|n| n as i32),
            luma_mip_dimensions: render.map(|n| (n / 32).max(1) as i32),
            luma_mip_level_to_use: 4,
            frame_index: picture.index as i32,
            device_to_view_depth: picture.depth_to_view,
            jitter_offset: picture.jitter,
            // Reprojection adds the displacement *to* the old position in UV.
            motion_vector_scale: [-1.; 2],
            downscale_factor: [0, 1].map(|i| render[i] as f32 / display[i] as f32),
            pre_exposure: picture.exposure,
            previous_frame_pre_exposure: if picture.index == 0 { picture.exposure } else { self.previous_exposure },
            tan_half_fov: picture.depth_to_view[2],
            jitter_phase_count: self.size.phases() as f32,
            delta_time: picture.seconds.min(1.),
            view_space_to_meters_factor: 1.,
            ..Default::default()
        }
        .words();
        words.push(0); // cbFSR2 has one trailing word of padding.
        gpu.queue.write_buffer(&self.constants, 0, bytemuck::cast_slice(&words));
    }

    pub(super) fn record(&mut self, gpu: &Gpu, graph: &mut Graph, picture: &Picture<'_>) -> Result<TextureView> {
        let side = (picture.index % 2) as usize;
        if self.groups[side].as_ref().is_none_or(|(sources, _)| sources != picture.sources) {
            let groups = self.groups(&gpu.device, picture.sources, side);
            gpu.check()?;
            self.groups[side] = Some((picture.sources.clone(), groups));
        }
        let groups = &self.groups[side].as_ref().expect("bound this direction").1;
        if picture.index == 0 {
            // Accumulation ignores old colour and locks on reset. Depth clip
            // still compares velocities to the previous dilated motion field.
            let clear = target(&self.history[1 - side].vectors, LoadOp::Clear(Color::TRANSPARENT));
            drop(graph.render("FSR reset", &[Some(clear)], None));
            let count = if self.kernels.core { 2 } else { 4 };
            write(gpu, &self.auto_exposure, &[-1., 1e8, 0., 0.][..count]);
        }
        self.upload(gpu, picture);
        // The colours have the exposure in them already. With the same one here FSR weighs
        // what the player sees, however bright the world is.
        if picture.exposure != self.previous_exposure {
            write(gpu, &self.exposure, &[picture.exposure]);
        }
        let dispatch = |graph: &mut Graph, i: usize, [x, y]: [u32; 2]| {
            let mut pass = graph.compute(STEPS[i].0);
            pass.set_pipeline(&self.kernels.steps[i]);
            pass.set_bind_group(0, &groups[i], &[]);
            pass.dispatch_workgroups(x, y, 1);
        };
        let render = self.size.render.map(|n| n.div_ceil(8));
        dispatch(graph, 0, self.tiles);
        if self.tail {
            dispatch(graph, 1, [1, 1]);
        }
        if let Some(buffer) = &self.atomic {
            graph.encoder.clear_buffer(buffer, 0, None);
        }
        dispatch(graph, 2, render);
        if let Some(buffer) = &self.atomic {
            let depth = self.previous_z.texture();
            let layout =
                TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch(depth.width())), rows_per_image: None };
            graph.encoder.copy_buffer_to_texture(
                TexelCopyBufferInfo { buffer, layout },
                depth.as_image_copy(),
                depth.size(),
            );
        }
        dispatch(graph, 3, render);
        dispatch(graph, 4, render);
        dispatch(graph, 5, self.size.display.map(|n| n.div_ceil(8)));
        self.previous_exposure = picture.exposure;
        Ok(self.history[side].color.clone())
    }
}
