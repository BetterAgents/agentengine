//! Draw the static scene from a room eye, or just its depths from a light.
//! The point of view and the light maps are independent of the player's camera.
use super::super::{
    Batch, Call, Frame, Gpu, Graph, Lamps, Materials, Result, ScenePass, World, at, depth,
    device::Resources,
    lamps::stride,
    materials::{DEPTH, SHADOW},
    probes::{self, Names},
    target,
    world::View,
};
use super::{
    SIDE, TEXELS, Tools,
    light::{Job, WIDTH},
    tools::{FAR, NEAR, PACKED},
};
use crate::{RoomMirror, Scene, Shadow, pose::*};
use agentengine_core::{Fault, jobs};
use agentengine_gpu::{initialized, wgpu::*};

/// The camera axes for probe_way. Cubes sampled by the card have the other
/// handedness. Reverse one coordinate when packing the strip, never the winding.
const FACES: [[V3; 2]; 6] = [
    [[1., 0., 0.], [0., 0., 1.]],
    [[-1., 0., 0.], [0., 0., -1.]],
    [[0., 1., 0.], [1., 0., 0.]],
    [[0., -1., 0.], [1., 0., 0.]],
    [[0., 0., 1.], [-1., 0., 0.]],
    [[0., 0., -1.], [1., 0., 0.]],
];

pub(super) struct Face {
    pub view: View,
    clip: M4,
    at: [u32; 2],
    side: u32,
}

impl Face {
    pub fn cube(eye: V3, near: f64, far: f64, side: u32, row: u32) -> [Self; 6] {
        let k = near / (far - near);
        let clip = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., k, -1.], [0., 0., k * far, 0.]];
        std::array::from_fn(|i| {
            let [ahead, right] = FACES[i];
            let back = scale(ahead, -1.);
            let pose = Pose { axes: [right, cross(back, right), back], origin: eye };
            let view = View {
                pose,
                near,
                far,
                width: 1.,
                height: 1.,
                shift: [0.; 2],
                parallel: false,
                shadow_anchor: [0.; 3],
                mirror: None,
            };
            Self { view, clip, at: [i as u32 * side, row], side }
        })
    }

    /// Cover the box, including the side facing away from the sun. The map takes
    /// positions relative to the eye and returns texels in the shared atlas.
    pub fn sun(room: &RoomMirror, to: V3, row: u32) -> (Self, [[f32; 4]; 4]) {
        let to = normalize(to);
        let up = if to[1].abs() > 0.99 { [0., 0., 1.] } else { [0., 1., 0.] };
        let right = normalize(cross(up, to));
        let [low, high] = room.bounds;
        let middle = sub(scale(add(low, high), 0.5), room.eye);
        let radius = length(sub(high, low)) * 0.5 + 0.25;
        let pose = Pose { origin: add(middle, scale(to, radius + 200.)), axes: [right, cross(to, right), to] };
        let (near, far) = (0.1, radius * 2. + 200.);
        let width = radius;
        let view = View {
            pose,
            near,
            far,
            width,
            height: width,
            shift: [0.; 2],
            parallel: true,
            shadow_anchor: [0.; 3],
            mirror: None,
        };
        let z = 1. / (far - near);
        let clip = [[1. / width, 0., 0., 0.], [0., 1. / width, 0., 0.], [0., 0., z, 0.], [0., 0., far * z, 1.]];
        let half = f64::from(WIDTH) * 0.5;
        let place = [[half, 0., 0., 0.], [0., -half, 0., 0.], [0., 0., 1., 0.], [half, half + f64::from(row), 0., 1.]];
        let map = to_f32(&mul(&place, &mul(&clip, &pose.inverse().matrix())));
        (Self { view, clip, at: [0, row], side: WIDTH }, map)
    }

    fn frame(&self, origin: V3) -> Frame {
        let pose = self.view.pose;
        Frame {
            view: to_f32(&pose.inverse().matrix()),
            inv_view: to_f32(&pose.matrix()),
            clip: to_f32(&self.clip),
            origin: origin.map(|v| v as f32),
            camera: pose.origin.map(|v| v as f32),
            viewport: [self.side as f32; 2],
            pixel: [1. / self.side as f32; 2],
            ambient: [1.; 3],
            sun: [0., 1., 0.],
            fill: [0., 1., 0.],
            exposure: 1.,
            ..Default::default()
        }
    }
}

pub(super) struct Set {
    world: World,
    materials: Materials,
    _meshes: Vec<crate::Mesh>,
    origin: V3,
    lamps: Lamps,
}

impl Set {
    /// What the room can see. The name of a capture leaves out what moves, so the capture must too, or it would keep the
    /// place that this had in the first picture. With `Rays::probes` the layers hold such things.
    pub fn batch(scene: &Scene, view: &crate::View, eye: V3) -> Batch {
        let shot = crate::View {
            camera: Pose { origin: eye, ..Default::default() },
            layers: super::layers(view),
            environment: view.environment.clone(),
            ..Default::default()
        };
        let mut batch = Batch::new(scene, &shot, &Default::default(), Default::default(), None);
        batch.instances.retain(|one| !scene.probe_mover(one.id));
        batch.kept = true;
        batch
    }

    pub fn new(
        gpu: &Gpu,
        scene: &Scene,
        view: &crate::View,
        pass: &ScenePass,
        cache: &mut Resources,
        names: &Names,
        eye: V3,
    ) -> Result<Self> {
        let mut batch = Self::batch(scene, view, eye);
        batch.lamps.clear();
        batch.instances.retain(|one| one.pass == 0 && scene.get(one.id).is_some_and(probes::counts));
        batch.instances.sort_by_key(|one| names.nodes.get(&one.id));
        for one in &mut batch.instances {
            (one.range, one.margins) = ([0., f64::INFINITY], [0.; 2]);
            if one.cast_shadow == Shadow::Only {
                one.cast_shadow = Shadow::On;
            }
        }
        let materials = super::materials(gpu, &batch, pass.quality, cache)?;
        let mut world = World::new(gpu, &batch, &materials, &mut cache.pages, None, &cache.layouts)?;
        world.upload(gpu);
        let mut graph = Graph::new(gpu, 0)?;
        world.motion(&mut graph);
        graph.submit(gpu)?;
        Ok(Self { world, materials, _meshes: batch.meshes, origin: batch.origin, lamps: Lamps::new(&gpu.device) })
    }

    /// Without a colour target these are the shadow pipelines, including cutouts.
    fn draw(
        &self,
        gpu: &Gpu,
        scene: &ScenePass,
        encoder: &mut CommandEncoder,
        faces: &[Face],
        solid: &TextureView,
        surface: Option<(&Tools, &TextureView)>,
    ) -> Result<()> {
        let step = stride(&gpu.device);
        let mut bytes = vec![0; step * faces.len()];
        for (to, face) in bytes.chunks_mut(step).zip(faces) {
            to[..size_of::<Frame>()].copy_from_slice(bytemuck::bytes_of(&face.frame(self.origin)));
        }
        let frames = initialized(gpu, "room cameras", &bytes, BufferUsages::UNIFORM)?;
        let calls = jobs::map(faces, |face| {
            let view = &face.view;
            if surface.is_some() {
                self.world.plan(&self.materials, view, &[vec![], vec![], vec![]], 16 * SIDE).opaque
            } else {
                let planes = view.frustum(view.near, view.far).planes.to_vec();
                let [_, _, list] = self.world.plan(&self.materials, view, &[vec![], vec![], planes], face.side).shadow;
                list
            }
        });
        let colors = surface.map(|(_, strip)| Some(target(strip, LoadOp::Clear(Color::TRANSPARENT))));
        let store = if surface.is_some() { StoreOp::Discard } else { StoreOp::Store };
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("room capture"),
            color_attachments: colors.as_slice(),
            depth_stencil_attachment: Some(depth(solid, LoadOp::Clear(0.), store)),
            ..Default::default()
        });
        if surface.is_some() {
            pass.set_bind_group(2, &scene.light_group, &[]);
        }
        let material = &self.materials;
        let find = |call: &Call| {
            if let Some((tools, _)) = surface {
                return tools.surface(material.kinds.get(call.kind)?);
            }
            if !call.own {
                return Some(&material.plain_shadow[call.shadow_cull]);
            }
            let both = material.two_sided[call.kind].as_ref().filter(|_| call.shadow_cull == 2);
            both.or(material.shadow[call.kind].as_ref())
        };
        for (i, (face, calls)) in faces.iter().zip(&calls).enumerate() {
            let [x, y] = face.at;
            pass.set_viewport(x as f32, y as f32, face.side as f32, face.side as f32, 0., 1.);
            pass.set_scissor_rect(x, y, face.side, face.side);
            let group = ScenePass::group(
                &gpu.device,
                &scene.layouts[0],
                &frames,
                i * step,
                &self.lamps,
                &scene.samplers,
                &self.world,
            );
            pass.set_bind_group(0, &group, &[]);
            let mut last = None;
            for call in calls {
                let key = (call.kind, call.shadow_cull, call.own);
                if last != Some(key) {
                    let Some(pipeline) = find(call) else {
                        if surface.is_some() {
                            return Err(Fault::new("A room surface has no capture pipeline")
                                .fix("Load its material with the room view before finish_loading"));
                        }
                        continue;
                    };
                    pass.set_pipeline(pipeline);
                    last = Some(key);
                }
                if let Some(group) = material.groups.get(call.group) {
                    pass.set_bind_group(1, group, call.row.as_slice());
                }
                self.world.bind(&mut pass, call.page);
                pass.draw_indexed(call.indices.clone(), call.base_vertex, call.instances.clone());
            }
        }
        Ok(())
    }

    /// The signed depth also tells whether the eye has landed in a wall.
    pub fn capture(&self, gpu: &Gpu, pass: &ScenePass, tools: &Tools, room: &RoomMirror) -> Result<Vec<u32>> {
        let faces = Face::cube(sub(room.eye, self.origin), NEAR, FAR, SIDE, 0);
        let size = Extent3d { width: 6 * SIDE, height: SIDE, depth_or_array_layers: 1 };
        let drawn = TextureUsages::RENDER_ATTACHMENT;
        let strip =
            agentengine_gpu::texture(&gpu.device, "room surfaces", size, PACKED, 1, drawn | TextureUsages::COPY_SRC);
        let solid = agentengine_gpu::texture(&gpu.device, "room depth", size, DEPTH, 1, drawn);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.draw(
            gpu,
            pass,
            &mut encoder,
            &faces,
            &solid.create_view(&Default::default()),
            Some((tools, &strip.create_view(&Default::default()))),
        )?;
        let read = staging(gpu, 16 * TEXELS);
        let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16 * size.width), rows_per_image: None };
        encoder.copy_texture_to_buffer(strip.as_image_copy(), TexelCopyBufferInfo { buffer: &read, layout }, size);
        let bytes = gpu.map_read(&read, gpu.submit(encoder)?)?;
        let words = bytemuck::cast_slice::<u8, [f32; 4]>(&bytes);
        let n = SIDE as usize;
        let mut packed = Vec::with_capacity(3 * TEXELS);
        for face in 0..6 {
            for y in 0..n {
                for x in 0..n {
                    let (u, v) = if matches!(face, 2 | 3) { (x, n - 1 - y) } else { (n - 1 - x, y) };
                    let [color, normal, glow, depth] = words[(v * 6 + face) * n + u].map(|v| v as u32);
                    packed.extend([color | ((depth >> 16) << 24), normal | (depth << 24), glow | ((depth >> 8) << 24)]);
                }
            }
        }
        Ok(packed)
    }

    /// Only changes in the places of the lights need this work. The room surface
    /// remains immutable, including while another view still uses the old mask.
    pub fn mask(
        &self,
        gpu: &Gpu,
        pass: &ScenePass,
        tools: &Tools,
        room: &RoomMirror,
        job: &Job,
        walls: &Buffer,
        save: bool,
    ) -> Result<(Buffer, Vec<u8>)> {
        let (faces, height) = job.faces(room, self.origin);
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
        let mask = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("room visibility"),
            size: (4 * TEXELS) as u64,
            usage,
            mapped_at_creation: false,
        });
        if faces.is_empty() {
            return Ok((mask, if save { vec![0; 4 * TEXELS] } else { Vec::new() }));
        }
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if height.max(WIDTH) > limit {
            return Err(Fault::new(format!(
                "mirror room {} needs a {WIDTH} × {height} shadow map, the card holds {limit} along an edge",
                room.key
            ))
            .fix("Reduce the number or range of lamps reaching this room"));
        }
        let size = Extent3d { width: WIDTH, height, depth_or_array_layers: 1 };
        let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        let atlas = agentengine_gpu::texture(&gpu.device, "shadows in a room", size, SHADOW, 1, usage);
        let view = atlas.create_view(&Default::default());
        let uniform = initialized(gpu, "room lights", bytemuck::bytes_of(job), BufferUsages::UNIFORM)?;
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("room masks"),
            layout: &tools.mask.get_bind_group_layout(0),
            entries: &[super::buffer(0, &uniform), super::buffer(1, walls), super::buffer(2, &mask), at(3, &view)],
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.draw(gpu, pass, &mut encoder, &faces, &view, None)?;
        {
            let mut step = encoder.begin_compute_pass(&Default::default());
            step.set_pipeline(&tools.mask);
            step.set_bind_group(0, &group, &[]);
            step.dispatch_workgroups(SIDE / 8, SIDE / 8, 6);
        }
        let bytes = if save {
            let read = staging(gpu, 4 * TEXELS);
            encoder.copy_buffer_to_buffer(&mask, 0, &read, 0, read.size());
            gpu.map_read(&read, gpu.submit(encoder)?)?.to_vec()
        } else {
            gpu.submit(encoder)?;
            Vec::new()
        };
        Ok((mask, bytes))
    }
}

fn staging(gpu: &Gpu, size: usize) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some("read room"),
        size: size as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}
