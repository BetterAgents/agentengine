//! The low-level fixture supplies the same four planes as motion without a window or scene.
use super::{Gpu, Graph, Picture, Result, Size, Sources, fsr, jitter, texture};
use crate::renderer::packing::half;
use agentengine_gpu::wgpu::{TextureFormat::*, *};
use std::sync::Arc;

#[test]
fn valid_sizes_and_jitter() {
    let small = Size { render: [129, 73], display: [257, 146] };
    assert!(small.check(257).is_ok());
    assert!(small.check(256).is_err());
    for render in [[0, 1], [1, 0], [128, 100], [257, 146], [258, 73]] {
        let fault = Size { render, ..small }.check(300).unwrap_err();
        assert!(!fault.fix.is_empty());
    }
    let offset = |i| jitter(small.render, small.display, i);
    assert_eq!(offset(0), offset(small.phases() as u32));
    assert_ne!(offset(0), offset(1));
    assert!(offset(u32::MAX).into_iter().all(|x| x.abs() <= 0.5));
}

struct Fixture {
    size: Size,
    input: Sources,
    fsr: fsr::Fsr,
}

fn write<T: bytemuck::Pod>(gpu: &Gpu, view: &TextureView, data: &[T]) {
    let t = view.texture();
    let row = size_of_val(data) as u32 / t.height();
    let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
    gpu.queue.write_texture(t.as_image_copy(), bytemuck::cast_slice(data), layout, t.size());
}

/// A striped sign, fine wires, a luminous spot and a moving red square with a translucent edge.
fn sample(x: f32, y: f32, shift: f32) -> ([f32; 3], f32, u8) {
    let background = [0.08, 0.22, 0.42];
    let u = x - shift;
    if (0.18..0.37).contains(&u) && (0.23..0.67).contains(&y) {
        return ([0.96, 0.03, 0.01], 0.75, 0);
    }
    if (0.37..0.43).contains(&u) && (0.28..0.57).contains(&y) {
        return ([0.47, 0.13, 0.22], 0.15, 140);
    }
    let color = if (x - 0.72).powi(2) + (y - 0.26).powi(2) < 0.0016 {
        [4., 2., 1.]
    } else if (y - 0.05 - x * 0.55).abs() < 0.004 || (x - 0.68 + y * 0.88).abs() < 0.004 {
        [0.01; 3]
    } else if (0.72..0.92).contains(&y) && (0.06..0.94).contains(&x) && ((x + y * 0.2) * 43.).fract() < 0.3 {
        [0.83, 0.71, 0.2]
    } else {
        background
    };
    (color, 0.15, 0)
}

pub(super) fn inputs(gpu: &Gpu, size: Size) -> Sources {
    let image = |format| texture(gpu, "test input", size.render, format, TextureUsages::COPY_DST);
    Sources { color: image(Rgba16Float), depth: image(R32Float), vectors: image(Rg16Float), reactive: image(R8Unorm) }
}

impl Fixture {
    fn new(gpu: &Gpu, kernels: Arc<fsr::Kernels>, size: Size) -> Result<Self> {
        let input = inputs(gpu, size);
        let fsr = fsr::Fsr::new(gpu, size, kernels)?;
        Ok(Self { size, input, fsr })
    }

    fn picture(&self, index: u32) -> Picture<'_> {
        Picture {
            sources: &self.input,
            jitter: jitter(self.size.render, self.size.display, index),
            index,
            exposure: 1.,
            seconds: 1. / 60.,
            depth_to_view: [-0.1 / 99.9, 10. / 99.9, 1., 0.5625],
        }
    }

    fn record(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        index: u32,
        shift: f32,
        speed: f32,
        sign: f32,
    ) -> Result<TextureView> {
        let mut picture = self.picture(index);
        let [w, h] = self.size.render;
        let prior = jitter(self.size.render, self.size.display, index.saturating_sub(1));
        let (mut color, mut depth, mut vectors, mut mask) = (vec![], vec![], vec![], vec![]);
        for y in 0..h {
            for x in 0..w {
                let u = (x as f32 + 0.5 - picture.jitter[0]) / w as f32;
                let v = (y as f32 + 0.5 - picture.jitter[1]) / h as f32;
                let ([r, g, b], z, reactive) = sample(u, v, shift);
                color.push([r, g, b, 1.].map(half));
                depth.push(z);
                let moves = index != 0 && (z > 0.5 || reactive != 0);
                let dx = if moves { speed } else { 0. };
                vectors.push([half(dx), 0]);
                // Check the previous sampled depth at the reprojected point.
                // The translucent edge writes motion but leaves depth alone.
                let previous = |x: f32, n: u32, j: f32| ((x * n as f32 + j).floor() + 0.5 - j) / n as f32;
                let px = previous(u - dx, w, prior[0]);
                let py = previous(v, h, prior[1]);
                let hidden = reactive == 0 && sample(px, py, shift - speed).1 != z;
                mask.push(if index == 0 || hidden { 255 } else { reactive });
            }
        }
        write(gpu, &self.input.color, &color);
        write(gpu, &self.input.depth, &depth);
        write(gpu, &self.input.vectors, &vectors);
        write(gpu, &self.input.reactive, &mask);
        picture.jitter = picture.jitter.map(|x| x * sign);
        let picture = Picture { sources: &self.input, ..picture };
        self.fsr.record(gpu, graph, &picture)
    }
}

fn read(gpu: &Gpu, view: &TextureView) -> Result<Vec<[u16; 3]>> {
    let t = view.texture();
    let row = t.width() * 8;
    let pitch = row.next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("read FSR"),
        size: u64::from(pitch) * u64::from(t.height()),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None };
    encoder.copy_texture_to_buffer(t.as_image_copy(), TexelCopyBufferInfo { buffer: &buffer, layout }, t.size());
    let bytes = gpu.map_read(&buffer, gpu.submit(encoder)?)?;
    let pixels: Vec<[u16; 3]> = bytes
        .chunks_exact(pitch as usize)
        .flat_map(|r| r[..row as usize].chunks_exact(8))
        .map(|p| std::array::from_fn(|i| u16::from_le_bytes([p[2 * i], p[2 * i + 1]])))
        .collect();
    assert!(pixels.iter().flatten().all(|v| v & 0x7c00 != 0x7c00));
    Ok(pixels)
}

fn linear(bits: u16) -> f32 {
    let power = i32::from((bits >> 10) & 31);
    let fraction = f32::from(bits & 1023) / 1024.;
    let value = (f32::from(u8::from(power != 0)) + fraction) * 2f32.powi(power.max(1) - 15);
    if bits & 0x8000 == 0 { value } else { -value }
}

fn reference(size: Size, shift: f32) -> Vec<[f32; 3]> {
    let [w, h] = size.display;
    let mut out = vec![];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.; 3];
            for i in 0..16 {
                let u = (x as f32 + ((i % 4) as f32 + 0.5) * 0.25) / w as f32;
                let v = (y as f32 + ((i / 4) as f32 + 0.5) * 0.25) / h as f32;
                let (c, ..) = sample(u, v, shift);
                for channel in 0..3 {
                    sum[channel] += c[channel] / 16.;
                }
            }
            out.push(sum);
        }
    }
    out
}

fn error(pixels: &[[u16; 3]], fine: &[[f32; 3]]) -> f32 {
    assert_eq!(pixels.len(), fine.len());
    let srgb = |x: f32| 255. * (1.055 * x.clamp(0., 1.).powf(1. / 2.4) - 0.055).max(0.);
    let sum: f32 =
        pixels.iter().flatten().zip(fine.iter().flatten()).map(|(a, b)| (srgb(linear(*a)) - srgb(*b)).abs()).sum();
    sum / (pixels.len() * 3) as f32
}

#[test]
fn fsr_reconstructs_odd_views_and_resets() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let chosen = Arc::new(fsr::Kernels::load(&gpu)?);
    let core = Arc::new(fsr::Kernels::make(&gpu, true)?);
    let size = Size { render: [193, 109], display: [289, 163] };
    let other = Size { render: [59, 33], display: [118, 66] };
    let mut a = Fixture::new(&gpu, chosen, size)?;
    let mut b = Fixture::new(&gpu, core.clone(), other)?;
    let mut control = Fixture::new(&gpu, core, size)?;
    let made = gpu.pipelines_made();
    // Warm up with different colours and submit an unrelated second view in the same graph.
    for i in 0..3 {
        a.record(&gpu, &mut graph, i, 0.4, 0.14, 1.)?;
        b.record(&gpu, &mut graph, i, -0.2, -0.1, 1.)?;
        graph.submit(&gpu)?;
    }
    a.record(&gpu, &mut graph, 3, 0.54, 0.14, 1.)?;
    graph.begin(&gpu);
    let fine = reference(size, 0.);
    let run = |graph: &mut Graph, a: &mut Fixture, b: &mut Fixture, c: &mut Fixture| -> Result<_> {
        let mut first = vec![];
        for i in 0..16 {
            let x = a.record(&gpu, graph, i, 0., 0., 1.)?;
            let y = b.record(&gpu, graph, i, 0.36, 0., 1.)?;
            let z = c.record(&gpu, graph, i, 0., 0., -1.)?;
            graph.submit(&gpu)?;
            if i == 0 {
                first = read(&gpu, &x)?;
            }
            if i == 15 {
                return Ok((first, read(&gpu, &x)?, read(&gpu, &y)?, read(&gpu, &z)?));
            }
        }
        unreachable!()
    };
    let (first, still, second, wrong) = run(&mut graph, &mut a, &mut b, &mut control)?;
    let difference = error(&still, &fine);
    let backwards = error(&wrong, &fine);
    let initial = error(&first, &fine);
    eprintln!("FSR mean error of 255, first {initial}, settled {difference}, inverted shift {backwards}");
    assert!(difference < 2. && difference < initial && difference < backwards);
    assert!(still.iter().any(|p| linear(p[0]) > 1.5));
    assert!(error(&second, &reference(other, 0.36)) < 12.);
    let (again, settled, independent, _) = run(&mut graph, &mut a, &mut b, &mut control)?;
    assert!(first == again && still == settled && second == independent);
    // The core shaders also have to reconstruct detail. Their wider writable
    // formats can round differently from the optional narrow ones.
    let (_, portable, _, _) = run(&mut graph, &mut control, &mut b, &mut a)?;
    assert!(error(&portable, &fine) < 2.);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn bad_motion_planes_and_invalid_camera_inputs_have_a_fix() -> Result<()> {
    let gpu = Gpu::headless()?;
    let size = Size { render: [17, 9], display: [34, 18] };
    let input = inputs(&gpu, size);
    let picture =
        Picture { sources: &input, jitter: [0.; 2], exposure: 1., seconds: 0., index: 0, depth_to_view: [1.; 4] };
    picture.check(size)?;
    let other = inputs(&gpu, Size { render: [16, 9], ..size });
    for broken in [
        Sources { color: input.depth.clone(), ..input.clone() },
        Sources { depth: input.vectors.clone(), ..input.clone() },
        Sources { reactive: other.reactive, ..input.clone() },
        Sources { vectors: other.vectors, ..input.clone() },
    ] {
        let fault = Picture { sources: &broken, ..picture }.check(size).unwrap_err();
        assert!(!fault.fix.is_empty());
    }
    for invalid in [
        Picture { jitter: [f32::NAN, 0.], ..picture },
        Picture { seconds: -0.1, ..picture },
        Picture { exposure: 0., ..picture },
        Picture { depth_to_view: [f32::INFINITY; 4], ..picture },
    ] {
        assert!(!invalid.check(size).unwrap_err().fix.is_empty());
    }
    Ok(())
}

#[test]
fn moving_box_leaves_no_red_trail_after_four_frames() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let kernels = Arc::new(fsr::Kernels::load(&gpu)?);
    let size = Size { render: [171, 97], display: [256, 145] };
    let mut moving = Fixture::new(&gpu, kernels.clone(), size)?;
    let mut reference = Fixture::new(&gpu, kernels, size)?;
    let [w, h] = size.display;
    for (from, to) in [(0., 0.38), (0.38, 0.)] {
        for i in 0..12 {
            let speed = if i == 8 { to - from } else { 0. };
            let a = moving.record(&gpu, &mut graph, i, if i < 8 { from } else { to }, speed, 1.)?;
            let b = reference.record(&gpu, &mut graph, i, to, 0., 1.)?;
            graph.submit(&gpu)?;
            if i != 11 {
                continue;
            }
            let (moving, still) = (read(&gpu, &a)?, read(&gpu, &b)?);
            let mut pixels = 0;
            let mut residual = 0.;
            let mut visible = 0;
            for y in 0..h {
                for x in 0..w {
                    let u = (x as f32 + 0.5) / w as f32 - from;
                    let v = (y as f32 + 0.5) / h as f32;
                    if (0.20..0.36).contains(&u) && (0.25..0.65).contains(&v) {
                        let at = (y * w + x) as usize;
                        let red = (linear(moving[at][0]) - linear(still[at][0])).max(0.);
                        residual += red;
                        visible += u32::from(red > 0.08);
                        pixels += 1;
                    }
                }
            }
            assert!(pixels > 1000);
            let mean = residual * 255. / pixels as f32;
            eprintln!("FSR after four frames, red excess {mean}/255 and {visible} outliers of {pixels}");
            assert!(mean < 2. && visible * 100 < pixels);
        }
    }
    Ok(())
}

#[test]
fn display_depth_and_coverage_follow_the_drawn_texel() -> Result<()> {
    use super::{display, materials};
    use TextureUsages as U;
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let size = Size { render: [3, 2], display: [6, 4] };
    let image = texture(&gpu, "history", size.display, Rgba16Float, U::COPY_DST);
    // Deliberately unrelated history alpha.
    write(&gpu, &image, &[[0.25, 0., 1., 0.].map(half); 24]);
    let target = |format| texture(&gpu, "resolved", size.display, format, U::RENDER_ATTACHMENT | U::COPY_SRC);
    let output = target(materials::OUTPUT);
    let z = target(materials::DEPTH);
    let mut resolve = display::Resolve::new(&gpu, display::pipeline(&gpu, materials::OUTPUT)?);
    for (n, jitter) in [[0.375, -0.375], [-0.375, 0.375]].into_iter().enumerate() {
        let input = inputs(&gpu, size);
        let depths: [f32; 6] = std::array::from_fn(|i| ((i + 1 + n) as f32) / 8.);
        write(&gpu, &input.depth, &depths);
        write(&gpu, &input.color, &depths.map(|a| [0., 0., 0., a].map(half)));
        let picture = Picture { sources: &input, jitter, index: 0, exposure: 1., seconds: 0., depth_to_view: [1.; 4] };
        resolve.draw(&gpu, &mut graph, &picture, &image, &output, &z, true);
        graph.submit(&gpu)?;
        let pixels = gpu.arrived(gpu.bring(output.texture())?)?;
        let depth = gpu.arrived(gpu.bring(z.texture())?)?;
        for (i, (color, d)) in pixels.chunks_exact(4).zip(depth.chunks_exact(4)).enumerate() {
            let texel =
                |p: usize, offset: f32, max: f32| (((p as f32 + 0.5) * 0.5 + offset).floor().clamp(0., max)) as usize;
            let expected = depths[texel(i % 6, jitter[0], 2.) + 3 * texel(i / 6, jitter[1], 1.)];
            assert_eq!(f32::from_le_bytes(d.try_into().unwrap()), expected);
            assert!(color[0].abs_diff(137) <= 1 && color[1..3] == [0, 255]);
            assert!(color[3].abs_diff((expected * 255.).round() as u8) <= 1);
        }
    }
    Ok(())
}

#[test]
fn reproject_in_both_directions_on_each_axis() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let kernels = Arc::new(fsr::Kernels::load(&gpu)?);
    let size = Size { render: [96, 64], display: [144, 96] };
    let [w, h] = size.render;
    let [width, height] = size.display;
    let input = inputs(&gpu, size);
    let texel = |x: f32, y: f32| {
        let l = ((x * 7. + y * 5.).rem_euclid(1.) - 0.5).abs() * 1.6 + 0.1;
        [l, 1. - l, 0.3]
    };
    let mut fine = vec![];
    for y in 0..height {
        for x in 0..width {
            fine.push(texel((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32));
        }
    }
    let mut forward = Fixture::new(&gpu, kernels.clone(), size)?;
    let mut reverse = Fixture::new(&gpu, kernels, size)?;
    let count = (w * h) as usize;
    write(&gpu, &input.depth, &vec![0.3f32; count]);
    for [dx, dy] in [[1., 0.], [-1., 0.], [0., 1.], [0., -1.]] {
        let step = [dx / w as f32, dy / h as f32];
        for index in 0..12 {
            let jitter = jitter(size.render, size.display, index);
            let mut color = Vec::with_capacity(count);
            for y in 0..h {
                for x in 0..w {
                    // Every run ends on the same subpixel ramp.
                    let u = (x as f32 + 0.5 - jitter[0]) / w as f32 + step[0] * (11 - index) as f32;
                    let v = (y as f32 + 0.5 - jitter[1]) / h as f32 + step[1] * (11 - index) as f32;
                    let [r, g, b] = texel(u, v);
                    color.push([r, g, b, 1.].map(half));
                }
            }
            write(&gpu, &input.color, &color);
            let mut draw = |fixture: &mut Fixture, sign: f32| -> Result<TextureView> {
                let vectors = step.map(|x| half(if index == 0 { 0. } else { sign * x }));
                write(&gpu, &fixture.input.vectors, &vec![vectors; count]);
                let sources = Sources { vectors: fixture.input.vectors.clone(), ..input.clone() };
                let picture = Picture { sources: &sources, ..fixture.picture(index) };
                fixture.fsr.record(&gpu, &mut graph, &picture)
            };
            let right = draw(&mut forward, 1.)?;
            let wrong = draw(&mut reverse, -1.)?;
            graph.submit(&gpu)?;
            if index == 11 {
                let right = error(&read(&gpu, &right)?, &fine);
                let wrong = error(&read(&gpu, &wrong)?, &fine);
                assert!(right < wrong, "motion ({dx},{dy}) forward {right}, backward {wrong}");
            }
        }
    }
    Ok(())
}
