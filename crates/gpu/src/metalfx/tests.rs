use super::*;
use crate::initialized;

const SMALL: [u32; 2] = [160, 90];
const LARGE: [u32; 2] = [320, 180];

/// A card that can do it, or nothing to test here.
fn card() -> Result<Option<Gpu>> {
    let gpu = Gpu::headless()?;
    let there = Scaler::new(&gpu, SMALL, LARGE);
    if let Err(fault) = there {
        eprintln!("not tested: {fault}");
        return Ok(None);
    }
    Ok(Some(gpu))
}

/// Stripes with a width of `STRIPE` pixels of the scene, far finer than one picture shows.
const STRIPE: f32 = 1.5;
fn stripes(x: f32, y: f32) -> f32 {
    if (x + 0.4 * y).rem_euclid(2. * STRIPE) < STRIPE { 1. } else { 0.1 }
}

struct Planes([TextureView; 4]);

impl Planes {
    fn new(gpu: &Gpu, [width, height]: [u32; 2]) -> Self {
        Self([COLOR, DEPTH, VECTORS, REACTIVE].map(|(format, _)| {
            let size = Extent3d { width, height, depth_or_array_layers: 1 };
            texture(&gpu.device, "input", size, format, 1, TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST)
                .create_view(&Default::default())
        }))
    }

    /// Stripes that have gone to `at` pixels of the scene, `step` of them since the last picture.
    fn draw(&self, gpu: &Gpu, graph: &mut Graph, [at, step, jitter]: [[f32; 2]; 3], exposure: f32) -> Result<()> {
        let size = self.0[0].texture().size();
        let mut color = Vec::new();
        for y in 0..size.height {
            for x in 0..size.width {
                let [x, y] = [x as f32 + 0.5 - jitter[0] - at[0], y as f32 + 0.5 - jitter[1] - at[1]];
                color.push([half(stripes(x, y) * exposure); 4]);
            }
        }
        // With the commands before the scaler, so that their order counts.
        let bytes = bytemuck::cast_slice(&color);
        let color = initialized(gpu, "stripes", bytes, BufferUsages::COPY_SRC)?;
        let layout = |bytes| TexelCopyBufferLayout { bytes_per_row: Some(size.width * bytes), ..Default::default() };
        graph.encoder.copy_buffer_to_texture(
            TexelCopyBufferInfo { buffer: &color, layout: layout(8) },
            self.0[0].texture().as_image_copy(),
            size,
        );
        let signed = |v: f32| if v == 0. { 0 } else { half(v.abs()) | u16::from(v < 0.) << 15 };
        let vector = [signed(step[0] / size.width as f32), signed(step[1] / size.height as f32)];
        let count = (size.width * size.height) as usize;
        let fill = |i: usize, texel: &[u8]| {
            let layout = layout(texel.len() as u32);
            gpu.queue.write_texture(self.0[i].texture().as_image_copy(), &texel.repeat(count), layout, size);
        };
        fill(1, &0.25f32.to_le_bytes());
        fill(2, bytemuck::cast_slice(&vector));
        fill(3, &[0]);
        Ok(())
    }

    fn picture(&self, jitter: [f32; 2], exposure: f32, reset: bool) -> Picture<'_> {
        let [color, depth, vectors, reactive] = &self.0;
        Picture { color, depth, vectors, reactive, jitter, exposure, reset }
    }
}

/// Sixteen points in a pixel, from half a pixel before its middle to half behind it.
fn shift(n: u32) -> [f32; 2] {
    let n = n % 16;
    [(n as f32 + 0.5) / 16. - 0.5, (n.reverse_bits() >> 28) as f32 / 16. - 0.46875]
}

fn read(gpu: &Gpu, graph: &mut Graph, image: &TextureView) -> Result<Vec<f32>> {
    let size = image.texture().size();
    let row = size.width * 8;
    let copy = texture(&gpu.device, "copy", size, HDR, 1, TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC);
    let post = gpu.blitter(HDR);
    post.copy(&gpu.device, &mut graph.encoder, image, &copy.create_view(&Default::default()));
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("copy"),
        size: u64::from(row * size.height),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let layout = TexelCopyBufferLayout { bytes_per_row: Some(row), ..Default::default() };
    let to = TexelCopyBufferInfo { buffer: &buffer, layout };
    graph.encoder.copy_texture_to_buffer(copy.as_image_copy(), to, size);
    let bytes = gpu.map_read(&buffer, graph.submit(gpu)?.index)?;
    Ok(bytes.as_chunks::<8>().0.iter().map(|texel| single(u16::from_le_bytes([texel[0], texel[1]]))).collect())
}

/// Only for numbers that are not tiny.
fn single(bits: u16) -> f32 {
    if bits & 0x7c00 == 0 { 0. } else { f32::from_bits((u32::from(bits & 0x7fff) << 13) + (112 << 23)) }
}

/// The mean distance to the stripes themselves, seen with 64 points in each pixel of the display.
fn error(image: &[f32], at: [f32; 2], exposure: f32) -> f32 {
    let scale = LARGE[0] as f32 / SMALL[0] as f32;
    let (mut sum, mut count) = (0., 0);
    for y in 20..LARGE[1] - 20 {
        for x in 20..LARGE[0] - 20 {
            let place = |n: u32, k: u32| (n as f32 + (k as f32 + 0.5) / 8.) / scale;
            let points = (0..64).map(|k| stripes(place(x, k % 8) - at[0], place(y, k / 8) - at[1]));
            let right = points.sum::<f32>() / 64.;
            sum += (image[(y * LARGE[0] + x) as usize] / exposure - right).abs();
            count += 1;
        }
    }
    sum / count as f32
}

#[test]
fn each_side_has_a_scale_that_the_card_can_do() {
    let fits = |render, display| check(render, display, [1., 3.]).is_ok();
    assert!(fits([320, 180], [640, 360]) && fits([1280, 720], [3840, 2160]) && fits([97, 55], [173, 98]));
    assert!(!fits([320, 180], [961, 540]) && !fits([320, 180], [960, 541]));
    assert!(!fits([0, 180], [320, 360]) && !fits([320, 0], [640, 360]));
    let fault = check([320, 180], [1280, 720], [1., 3.]).unwrap_err();
    assert!(fault.cause.contains("320 by 180 to 1280 by 720") && fault.fix.contains("240 and 720"), "{fault}");
}

#[test]
fn a_system_without_the_framework_says_what_it_needs() -> Result<()> {
    let gpu = Gpu::headless()?;
    let fault = Scaler::prepare(&gpu, None, SMALL, LARGE).err().expect("no class");
    assert!(fault.cause.contains("macOS 14") && !fault.fix.is_empty(), "{fault}");
    gpu.check()
}

#[test]
fn still_and_moving_stripes_come_out_finer_than_they_were_drawn() -> Result<()> {
    let Some(gpu) = card()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    // What is told to the scaler is true, or has another sign, or is left out.
    let mut run = |step: [f32; 2], [jitter, motion]: [f32; 2]| -> Result<f32> {
        let mut scaler = Scaler::new(&gpu, SMALL, LARGE)?;
        let planes = Planes::new(&gpu, SMALL);
        for n in 0..32 {
            let at = step.map(|v| v * n as f32);
            planes.draw(&gpu, &mut graph, [at, step.map(|v| v * motion), shift(n)], 1.)?;
            let picture = planes.picture(shift(n).map(|v| v * jitter), 1., n == 0);
            let image = scaler.record(&gpu, &mut graph, &picture)?;
            if n < 31 {
                graph.submit(&gpu)?.wait(&gpu)?;
            } else {
                return Ok(error(&read(&gpu, &mut graph, &image)?, at, 1.));
            }
        }
        unreachable!()
    };
    let still = run([0.; 2], [1., 1.])?;
    let wrong = [run([0.; 2], [-1., 1.])?, run([0.; 2], [0., 1.])?];
    println!("still {still}, with another jitter {wrong:?}");
    let moving = run([0.8, -0.3], [1., 1.])?;
    let astray = [run([0.8, -0.3], [1., -1.])?, run([0.8, -0.3], [1., 0.])?];
    println!("moving {moving}, with other vectors {astray:?}");
    assert!(wrong.iter().all(|other| still < 0.6 * other));
    assert!(astray.iter().all(|other| moving < 0.8 * other));
    gpu.check()
}

#[test]
fn a_new_exposure_keeps_what_was_seen_before() -> Result<()> {
    let Some(gpu) = card()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let planes = Planes::new(&gpu, SMALL);
    for (first, last) in [(1., 0.25), (0.25, 1.)] {
        let mut scaler = Scaler::new(&gpu, SMALL, LARGE)?;
        let mut errors = Vec::new();
        for n in 0..17 {
            let exposure = if n < 16 { first } else { last };
            planes.draw(&gpu, &mut graph, [[0.; 2], [0.; 2], shift(n)], exposure)?;
            let image = scaler.record(&gpu, &mut graph, &planes.picture(shift(n), exposure, n == 0))?;
            if n < 15 {
                graph.submit(&gpu)?.wait(&gpu)?;
            } else {
                errors.push(error(&read(&gpu, &mut graph, &image)?, [0.; 2], exposure));
            }
        }
        println!("before and after {errors:?}");
        assert!(errors[0] < 0.05 && errors[1] < 1.1 * errors[0]);
    }
    gpu.check()
}

#[test]
fn a_lost_recording_retires_the_scaler_and_spares_the_card() -> Result<()> {
    let Some(gpu) = card()? else { return Ok(()) };
    let planes = Planes::new(&gpu, SMALL);
    let one = |scaler: &mut Scaler, graph: &mut Graph| -> Result<TextureView> {
        planes.draw(&gpu, graph, [[0.; 2]; 3], 1.)?;
        scaler.record(&gpu, graph, &planes.picture([0.; 2], 1., true))
    };
    let mut graph = Graph::new(&gpu, 0)?;
    let mut first = Scaler::new(&gpu, SMALL, LARGE)?;
    let image = one(&mut first, &mut graph)?;
    let expected = read(&gpu, &mut graph, &image)?;
    for dropped in [false, true, false, true] {
        let mut graph = Graph::new(&gpu, 0)?;
        let mut scaler = Scaler::new(&gpu, SMALL, LARGE)?;
        let image = one(&mut scaler, &mut graph)?;
        // Still on its way to the card while the next recording is lost.
        graph.submit(&gpu)?;
        one(&mut scaler, &mut graph)?;
        if dropped {
            graph = Graph::new(&gpu, 0)?;
        } else {
            graph.begin(&gpu);
        }
        for _ in 0..2 {
            let fault = one(&mut scaler, &mut graph).unwrap_err();
            assert!(fault.cause.contains("recorded and not drawn"), "{fault}");
        }
        drop(scaler);
        assert!(read(&gpu, &mut graph, &image)? == expected);
        // Another one on the same card works, and forgets on demand.
        let mut fresh = Scaler::new(&gpu, SMALL, LARGE)?;
        for _ in 0..3 {
            one(&mut fresh, &mut graph)?;
            graph.submit(&gpu)?;
        }
        let image = one(&mut fresh, &mut graph)?;
        assert!(read(&gpu, &mut graph, &image)? == expected);
    }
    gpu.check()
}

#[test]
fn a_wrong_texture_is_refused_and_the_graph_goes_on() -> Result<()> {
    let Some(gpu) = card()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scaler = Scaler::new(&gpu, SMALL, LARGE)?;
    let (good, other) = (Planes::new(&gpu, SMALL), Planes::new(&gpu, LARGE));
    good.draw(&gpu, &mut graph, [[0.; 2]; 3], 1.)?;
    let wrong = Picture { depth: &other.0[1], ..good.picture([0.; 2], 1., true) };
    let fault = scaler.record(&gpu, &mut graph, &wrong).unwrap_err();
    assert!(fault.cause.contains("R32Float texture of 160 by 90"), "{fault}");
    assert!(scaler.record(&gpu, &mut graph, &good.picture([0.; 2], 1., true)).is_err(), "retired");
    let color = read(&gpu, &mut graph, &good.0[0])?;
    assert_eq!(single(half(stripes(0.5, 0.5))), color[0]);
    gpu.check()
}
