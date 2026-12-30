//! The low-level fixture supplies the same four planes as motion without a window or scene.
use super::{Gpu, Graph, Picture, Result, Size, Sources, fsr, jitter, texture};
use crate::{Method, renderer::packing::half};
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
    assert_eq!(offset(0), offset(small.phases()));
    assert_ne!(offset(0), offset(1));
    assert!(offset(u32::MAX).into_iter().all(|x| x.abs() <= 0.5));
    // FSR counts on this sequence. The other methods accept any that covers the pixel evenly.
    use sp_fidelity::fsr2::{ffx_fsr2_get_jitter_offset, ffx_fsr2_get_jitter_phase_count};
    for (render, display) in [([640, 360], [960, 540]), ([129, 73], [257, 146]), ([1477, 831], [2560, 1440])] {
        let count = ffx_fsr2_get_jitter_phase_count(render[0] as i32, display[0] as i32);
        assert_eq!(Size { render, display }.phases(), count as u32);
        for i in 0..2 * count {
            let (x, y) = ffx_fsr2_get_jitter_offset(i, count).unwrap();
            let own = jitter(render, display, i as u32);
            assert!((own[0] + x).abs() < 1e-6 && (own[1] + y).abs() < 1e-6, "{i} {own:?} {x} {y}");
        }
    }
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
    Sources {
        color: image(Rgba16Float),
        depth: image(R32Float),
        vectors: image(Rg16Float),
        reactive: image(R8Unorm),
        blend: image(R8Unorm),
    }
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
        let (mut color, mut depth, mut vectors, mut mask, mut blend) = (vec![], vec![], vec![], vec![], vec![]);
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
                blend.push(reactive);
            }
        }
        write(gpu, &self.input.color, &color);
        write(gpu, &self.input.depth, &depth);
        write(gpu, &self.input.vectors, &vectors);
        write(gpu, &self.input.reactive, &mask);
        write(gpu, &self.input.blend, &blend);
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

/// The last of `count` pictures of something flat, in light of this strength.
fn still(
    gpu: &Gpu,
    kernels: &Arc<fsr::Kernels>,
    (size, count): (Size, u32),
    (light, reactive): (f32, u8),
    color: impl Fn(u32, f32, f32) -> [f32; 3],
) -> Result<Vec<[u16; 3]>> {
    let mut graph = Graph::new(gpu, 0)?;
    let mut fixture = Fixture::new(gpu, kernels.clone(), size)?;
    let [w, h] = size.render;
    let input = fixture.input.clone();
    write(gpu, &input.depth, &vec![0.3f32; (w * h) as usize]);
    write(gpu, &input.reactive, &vec![reactive; (w * h) as usize]);
    for index in 0..count {
        let picture = fixture.picture(index);
        let mut drawn = vec![];
        for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
            let at = |n: u32, axis: usize| (n as f32 + 0.5 - picture.jitter[axis]) / size.render[axis] as f32;
            let [r, g, b] = color(index, at(x, 0), at(y, 1));
            drawn.push([r, g, b, 1.].map(half));
        }
        write(gpu, &input.color, &drawn);
        let picture = Picture { sources: &input, exposure: light, ..picture };
        let image = fixture.fsr.record(gpu, &mut graph, &picture)?;
        graph.submit(gpu)?;
        if index + 1 == count {
            return read(gpu, &image);
        }
    }
    unreachable!()
}

#[test]
fn a_slope_of_light_does_not_grow_darker() -> Result<()> {
    let gpu = Gpu::headless()?;
    let size = Size { render: [96, 64], display: [144, 96] };
    let slope = |x: f32, y: f32| [0.08 + 0.05 * x, 0.18 + 0.1 * y, 0.4 + 0.15 * x];
    for core in [false, true] {
        let kernels = Arc::new(if core { fsr::Kernels::make(&gpu, true)? } else { fsr::Kernels::load(&gpu)? });
        let image = still(&gpu, &kernels, (size, 48), (1., 0), |_, x, y| slope(x, y))?;
        let mut sums = [[0f32; 3]; 2];
        for (i, pixel) in image.iter().enumerate() {
            let [x, y] = [i % 144, i / 144];
            if (8..136).contains(&x) && (8..88).contains(&y) {
                let right = slope((x as f32 + 0.5) / 144., (y as f32 + 0.5) / 96.);
                for c in 0..3 {
                    sums[0][c] += linear(pixel[c]);
                    sums[1][c] += right[c];
                }
            }
        }
        let loss = [0, 1, 2].map(|c| 100. * (sums[0][c] / sums[1][c] - 1.));
        eprintln!("FSR after 48 pictures, core {core}, light changed by {loss:?} percent");
        assert!(loss.iter().all(|v| v.abs() < 0.2), "{loss:?}");
    }
    Ok(())
}

#[test]
fn the_brightness_of_the_world_does_not_change_the_picture() -> Result<()> {
    let gpu = Gpu::headless()?;
    let kernels = Arc::new(fsr::Kernels::load(&gpu)?);
    let size = Size { render: [96, 64], display: [144, 96] };
    let shown = |_: u32, x: f32, y: f32| sample(x, y, 0.).0;
    // The colours arrive with the exposure in them, so all three are the same to the eye.
    let [dim, plain, bright] = [8., 1., 0.125].map(|exposure| still(&gpu, &kernels, (size, 16), (exposure, 0), shown));
    let (dim, plain, bright) = (dim?, plain?, bright?);
    let most = |a: &[[u16; 3]], b: &[[u16; 3]]| {
        a.iter().flatten().zip(b.iter().flatten()).map(|(a, b)| (linear(*a) / linear(*b) - 1.).abs()).fold(0., f32::max)
    };
    let most = [most(&dim, &plain), most(&bright, &plain)];
    eprintln!("FSR in a dim and a bright world, largest change {most:?}");
    assert!(most.iter().all(|v| *v < 0.005), "{most:?}");
    Ok(())
}

#[test]
fn a_pixel_without_a_trusted_past_still_smooths_a_little() -> Result<()> {
    let gpu = Gpu::headless()?;
    let kernels = Arc::new(fsr::Kernels::load(&gpu)?);
    let size = Size { render: [96, 64], display: [144, 96] };
    // The last picture is the same. Those before it had less contrast.
    let last = size.phases();
    let run = |past: f32| {
        let fence = |i: u32, x: f32, _: f32| {
            let light = if (x * 61.).fract() < 0.4 { 0.8 } else { 0.1 };
            [if i == last { light } else { 0.4 + past * (light - 0.4) }; 3]
        };
        still(&gpu, &kernels, (size, last + 1), (1., 255), fence)
    };
    let (soft, hard) = (run(0.5)?, run(1.)?);
    assert!(soft.iter().zip(&hard).filter(|(a, b)| a != b).count() > soft.len() / 4);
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
        Sources { blend: other.blend, ..input.clone() },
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
        resolve.draw(&gpu, &mut graph, &picture, (&image, Some(Method::Fsr)), &output, &z, true);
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
fn a_picture_without_a_method_is_enlarged_where_it_was_drawn() -> Result<()> {
    use super::{display, materials};
    use TextureUsages as U;
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let size = Size { render: [16, 9], display: [32, 18] };
    let target = |format| texture(&gpu, "resolved", size.display, format, U::RENDER_ATTACHMENT | U::COPY_SRC);
    let (output, z) = (target(Rgba16Float), target(materials::DEPTH));
    let mut resolve = display::Resolve::new(&gpu, display::pipeline(&gpu, Rgba16Float)?);
    let input = inputs(&gpu, size);
    for jitter in [[0.; 2], [0.25, -0.375]] {
        // A slope has the same value wherever the camera moves its samples.
        let mut slope = vec![];
        for (y, x) in (0..9).flat_map(|y| (0..16).map(move |x| (y as f32, x as f32))) {
            slope.push([(x + 0.5 - jitter[0]) / 16., (y + 0.5 - jitter[1]) / 9., 0.5, 1.].map(half));
        }
        write(&gpu, &input.color, &slope);
        let picture = Picture { sources: &input, jitter, index: 0, exposure: 1., seconds: 0., depth_to_view: [1.; 4] };
        resolve.draw(&gpu, &mut graph, &picture, (&input.color, None), &output, &z, false);
        graph.submit(&gpu)?;
        for (i, pixel) in read(&gpu, &output)?.iter().enumerate() {
            let [x, y] = [i % 32, i / 32];
            if (2..30).contains(&x) && (2..16).contains(&y) {
                let right = [(x as f32 + 0.5) / 32., (y as f32 + 0.5) / 18., 0.5];
                assert!((0..3).all(|c| (linear(pixel[c]) - right[c]).abs() < 2e-3), "{x} {y} {pixel:?} {right:?}");
            }
        }
    }
    Ok(())
}

#[test]
fn a_dark_line_before_the_sky_keeps_its_hue_with_metalfx() -> Result<()> {
    use super::{display, materials};
    use TextureUsages as U;
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let size = Size { render: [5; 2], display: [5; 2] };
    let target = |format| texture(&gpu, "resolved", size.display, format, U::RENDER_ATTACHMENT | U::COPY_SRC);
    let (output, z) = (target(Rgba16Float), target(materials::DEPTH));
    let image = texture(&gpu, "history", size.display, Rgba16Float, U::COPY_DST);
    let (sky, iron, leaf) = ([0.25, 0.5, 1.], [0.0625, 0.03125, 0.03125], [0.125, 0.5, 0.125]);
    // What MetalFX makes of a thin line in motion: the brightness of a mixture, with too little red.
    let teal = [0.0625, 0.25, 0.5];
    write(&gpu, &image, &[[teal[0], teal[1], teal[2], 1.].map(half); 25]);
    let mut middle = |method, solid: [f32; 3], behind: f32| -> Result<[f32; 3]> {
        let input = inputs(&gpu, size);
        let line = |i: usize| i % 5 == 2;
        let color = |i| if line(i) { solid } else { sky };
        let colors: [_; 25] = std::array::from_fn(|i| color(i).map(half)).map(|[r, g, b]| [r, g, b, half(1.)]);
        write(&gpu, &input.color, &colors);
        write(&gpu, &input.depth, &std::array::from_fn::<f32, 25, _>(|i| if line(i) { 0.5 } else { behind }));
        let picture =
            Picture { sources: &input, jitter: [0.; 2], index: 0, exposure: 1., seconds: 0., depth_to_view: [1.; 4] };
        let mut resolve = display::Resolve::new(&gpu, display::pipeline(&gpu, Rgba16Float)?);
        resolve.draw(&gpu, &mut graph, &picture, (&image, method), &output, &z, false);
        graph.submit(&gpu)?;
        Ok(read(&gpu, &output)?[12].map(linear))
    };
    let mended = middle(Some(Method::MetalFx), iron, 0.)?;
    let share: [f32; 3] = std::array::from_fn(|c| (mended[c] - iron[c]) / (sky[c] - iron[c]));
    assert!(share.iter().all(|s| (s - share[0]).abs() < 0.01), "a third colour in {mended:?}: {share:?}");
    assert!((0.4..0.7).contains(&share[0]), "{share:?}");
    // The others stay as they came: another method, a leaf that is no darker than the sky, a wall behind the line.
    assert_eq!(middle(Some(Method::Fsr), iron, 0.)?, teal);
    assert_eq!(middle(Some(Method::MetalFx), leaf, 0.)?, teal);
    assert_eq!(middle(Some(Method::MetalFx), iron, 0.25)?, teal);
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
