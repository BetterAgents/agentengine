use crate::{Session, driver};
use agentengine_core::{Fault, Result};
use std::{ops::RangeInclusive, sync::Arc};
use wgpu::{
    Color, CommandBuffer, CommandEncoder, Device, Extent3d, LoadOp, Operations, RenderPassColorAttachment,
    RenderPassDescriptor, StoreOp, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    wgc::resource::ParentDevice,
};

const SAMPLED: TextureUsages = TextureUsages::TEXTURE_BINDING;
const EXPOSURE: TextureUsages = SAMPLED.union(TextureUsages::COPY_DST);
const OUTPUT: TextureUsages = SAMPLED.union(TextureUsages::STORAGE_BINDING).union(TextureUsages::RENDER_ATTACHMENT);

/// All views are whole, initialized textures in input pixels.
pub struct Inputs<'a> {
    pub color: &'a TextureView,
    pub depth: &'a TextureView,
    pub vectors: &'a TextureView,
    pub reactive: &'a TextureView,
    /// Geometric displacement already applied to the projection, right and down positive.
    pub jitter: [f32; 2],
    /// Multiplier already applied to linear colour.
    pub pre_exposure: f32,
    /// Zero after a cut, gap or unpresented picture.
    pub index: u32,
}

/// History, output and exposure are private to one camera.
pub struct Scaler {
    feature: driver::Feature,
    device: Device,
    render: [u32; 2],
    display: [u32; 2],
    output: TextureView,
    exposure: TextureView,
    previous: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

// Start with the preset nearest the requested input height. Only NGX's returned
// interval decides if it can actually render both axes at this size.
fn mode(render: [u32; 2], display: [u32; 2], limit: u32) -> Result<Mode> {
    let [w, h] = render.map(u64::from);
    let [x, y] = display.map(u64::from);
    if w.min(h) == 0 || w > x || h >= y || x.max(y) > u64::from(limit) || (w * y).abs_diff(h * x) > y {
        return Err(Fault::new(format!("Invalid DLSS sizes {render:?} to {display:?}"))
            .fix(format!("Use a smaller scene with the display's aspect ratio and at most {limit} pixels per side")));
    }
    let scale = render[1] as f32 / display[1] as f32;
    Ok(if scale >= 0.625 {
        Mode::Quality
    } else if scale >= 0.54 {
        Mode::Balanced
    } else if scale >= 5. / 12. {
        Mode::Performance
    } else {
        Mode::UltraPerformance
    })
}

fn check_size(render: [u32; 2], range: RangeInclusive<[u32; 2]>) -> Result {
    // RangeInclusive::contains on an array compares lexicographically.
    let (min, max) = range.into_inner();
    if (0..2).any(|i| !(min[i]..=max[i]).contains(&render[i])) {
        return Err(Fault::new(format!("DLSS input {render:?} is outside {min:?} to {max:?}"))
            .fix("Change render_height or use FSR"));
    }
    Ok(())
}

fn image(
    label: &'static str,
    [width, height]: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> TextureDescriptor<'static> {
    TextureDescriptor {
        label: Some(label),
        size: Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

fn whole<L, V>(
    desc: &wgpu::wgt::TextureDescriptor<L, V>,
    size: [u32; 2],
    format: TextureFormat,
    usage: TextureUsages,
) -> bool {
    desc.dimension == TextureDimension::D2
        && desc.size.depth_or_array_layers == 1
        && desc.sample_count == 1
        && desc.mip_level_count == 1
        && [desc.size.width, desc.size.height] == size
        && desc.format == format
        && desc.usage.contains(usage)
}

impl Session {
    /// Load one camera's scaler before recording. NGX submits its creation commands here.
    pub fn prepare(&self, render: [u32; 2], display: [u32; 2]) -> Result<Scaler> {
        let device = &self.device;
        let mode = mode(render, display, device.limits().max_texture_dimension_2d)?;
        for (format, usage) in [
            (TextureFormat::Rgba16Float, OUTPUT),
            (TextureFormat::R32Float, EXPOSURE),
            (TextureFormat::Rg16Float, SAMPLED),
            (TextureFormat::R8Unorm, SAMPLED),
        ] {
            if !self.adapter.get_texture_format_features(format).allowed_usages.contains(usage) {
                return Err(Fault::new(format!("DLSS needs {usage:?} for {format:?} on this adapter"))
                    .fix("Update the Vulkan driver or select FSR"));
            }
        }
        let core = device.as_core().ok_or_else(wrong_device)?;
        if !core.is_valid() || !Arc::ptr_eq(core.adapter(), &self.adapter.as_core().ok_or_else(wrong_device)?) {
            return Err(wrong_device());
        }
        self.queue.as_core().ok_or_else(wrong_device)?.same_device(&core).map_err(|_| wrong_device())?;
        let (feature, range) = self.sdk.prepare(&self.adapter, device, &self.queue, display, mode)?;
        check_size(render, range)?;
        let output = device.create_texture(&image("DLSS display", display, TextureFormat::Rgba16Float, OUTPUT));
        let exposure = device.create_texture(&image("DLSS unit exposure", [1, 1], TextureFormat::R32Float, EXPOSURE));
        self.queue.write_texture(exposure.as_image_copy(), &1f32.to_le_bytes(), Default::default(), exposure.size());
        Ok(Scaler {
            feature,
            device: device.clone(),
            render,
            display,
            output: output.create_view(&Default::default()),
            exposure: exposure.create_view(&Default::default()),
            previous: None,
        })
    }
}

fn wrong_device() -> Fault {
    Fault::new("DLSS resources need the same live Vulkan device")
        .fix("Recreate the scaler and its inputs on the renderer's device")
}

#[derive(Debug, PartialEq)]
pub(super) struct Arguments {
    pub size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
}

fn arguments(
    render: [u32; 2],
    jitter: [f32; 2],
    exposure: f32,
    index: u32,
    previous: Option<u32>,
) -> Result<Arguments> {
    if !jitter.iter().all(|v| v.abs() <= 0.5) || !exposure.is_finite() || exposure <= 0. {
        return Err(Fault::new("Invalid DLSS jitter or pre-exposure")
            .fix("Use at most half a pixel of shift per axis and a positive finite exposure multiplier"));
    }
    // Motion is current minus previous UV. NGX needs pixels back to the previous position.
    let motion = render.map(|n| -(n as f32));
    let reset = index == 0 || previous != Some(index.wrapping_sub(1));
    Ok(Arguments { size: render, jitter, motion, pre_exposure: exposure, reset })
}

impl Scaler {
    fn check(&self, encoder: &CommandEncoder, inputs: &Inputs<'_>) -> Result {
        let device = self.device.as_core().ok_or_else(wrong_device)?;
        if !device.is_valid() {
            return Err(wrong_device());
        }
        encoder.as_core().ok_or_else(wrong_device)?.same_device(&device).map_err(|_| wrong_device())?;
        let views = [
            ("colour", inputs.color, self.render, TextureFormat::Rgba16Float, SAMPLED),
            ("depth", inputs.depth, self.render, TextureFormat::R32Float, SAMPLED),
            ("motion", inputs.vectors, self.render, TextureFormat::Rg16Float, SAMPLED),
            ("reactive mask", inputs.reactive, self.render, TextureFormat::R8Unorm, SAMPLED),
            ("exposure", &self.exposure, [1, 1], TextureFormat::R32Float, EXPOSURE),
            ("output", &self.output, self.display, TextureFormat::Rgba16Float, OUTPUT),
        ];
        for (i, &(name, view, size, format, usage)) in views.iter().enumerate() {
            let texture = view.texture();
            let core = texture.as_core().ok_or_else(wrong_device)?;
            core.same_device(&device).map_err(|_| wrong_device())?;
            view.as_core().ok_or_else(wrong_device)?.same_device(&device).map_err(|_| wrong_device())?;
            if !whole(core.descriptor(), size, format, usage)
                || views[..i].iter().any(|(_, earlier, ..)| earlier.texture() == texture)
                || !self.feature.live(view)
            {
                return Err(Fault::new(format!("Invalid DLSS {name} texture")).fix(format!(
                    "Use a live, separate 2D {format:?} texture of size {size:?} with one sample, one mip and {usage:?}"
                )));
            }
        }
        Ok(())
    }

    /// Append barriers and return the native commands and their full display image.
    ///
    /// # Safety
    /// Supply initialized, unswizzled whole views. Do not destroy resources while in use.
    /// Submit the returned buffer immediately after this encoder in the same queue submission.
    /// If abandoned or unsuccessful, discard the scaler and never consume that output.
    #[allow(unsafe_code)]
    pub unsafe fn record(
        &mut self,
        device: &Device,
        encoder: &mut CommandEncoder,
        inputs: Inputs<'_>,
    ) -> Result<(CommandBuffer, TextureView)> {
        if device != &self.device {
            return Err(wrong_device());
        }
        let args = arguments(self.render, inputs.jitter, inputs.pre_exposure, inputs.index, self.previous)?;
        self.check(encoder, &inputs)?;
        if self.previous.is_none() {
            // Establish initialization in wgpu before a native write escapes its tracking.
            drop(encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("initialize DLSS output"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations { load: LoadOp::Clear(Color::BLACK), store: StoreOp::Store },
                })],
                ..Default::default()
            }));
        }
        let buffer = self.feature.render(encoder, &inputs, &self.exposure, &self.output, args)?;
        self.previous = Some(inputs.index);
        Ok((buffer, self.output.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_output_covers_every_texel_and_accepts_a_storage_write() {
        let format = TextureFormat::Rgba16Float;
        let size = [640, 360];
        let output = image("output", size, format, OUTPUT);
        let valid = |desc: &TextureDescriptor<'_>| whole(desc, size, format, OUTPUT);
        assert!(valid(&output));
        assert!(output.usage.contains(SAMPLED | TextureUsages::STORAGE_BINDING | TextureUsages::RENDER_ATTACHMENT));
        assert!(!valid(&image("small", [640, 359], format, OUTPUT)));
        assert!(!valid(&image("wrong format", size, TextureFormat::Rgba8Unorm, OUTPUT)));
        assert!(!valid(&image("read only", size, format, SAMPLED)));
        assert!(!valid(&TextureDescriptor { sample_count: 4, ..output.clone() }));
        assert!(!valid(&TextureDescriptor { mip_level_count: 2, ..output.clone() }));
        assert!(!valid(&TextureDescriptor { dimension: TextureDimension::D3, ..output.clone() }));
        let mut array = output;
        array.size.depth_or_array_layers = 2;
        assert!(!valid(&array));
    }

    #[test]
    fn choose_by_scale_and_check_each_axis_of_the_returned_range() {
        let display = [1920, 1080];
        for (render, expected) in [
            ([1280, 720], Mode::Quality),
            ([1113, 626], Mode::Balanced),
            ([960, 540], Mode::Performance),
            ([640, 360], Mode::UltraPerformance),
        ] {
            assert_eq!(mode(render, display, 2048).unwrap(), expected);
        }
        for invalid in [[0, 200], [1, 0], display, [1921, 720], [960, 1081], [1919, 1080], [960, 900]] {
            assert!(mode(invalid, display, 2048).is_err());
        }
        assert!(mode([1280, 720], display, 1024).is_err());
        let allowed = [960, 540]..=[1280, 720];
        for size in [[960, 540], [1280, 720], [1114, 626]] {
            assert!(check_size(size, allowed.clone()).is_ok());
        }
        for size in [[1114, 539], [1114, 721], [959, 640], [1281, 640]] {
            assert!(check_size(size, allowed.clone()).is_err());
        }
    }

    #[test]
    fn displacements_point_back_and_history_requires_consecutive_presentations() {
        let frame = |index, previous| arguments([1280, 720], [0.25, -0.375], 2., index, previous).unwrap();
        let first = frame(0, None);
        assert_eq!(first.size, [1280, 720]);
        assert_eq!(first.jitter, [0.25, -0.375]);
        assert_eq!(first.pre_exposure, 2.);
        assert!(first.reset);
        let scale = first.motion;
        assert_eq!([scale[0] * (10. / 1280.), scale[1] * (-9. / 720.)], [-10., 9.]);
        assert!(!frame(1, Some(0)).reset);
        assert!(!frame(8, Some(7)).reset);
        assert!(frame(0, Some(7)).reset);
        assert!(frame(0, Some(u32::MAX)).reset);
        assert!(frame(8, None).reset);
        assert!(frame(8, Some(6)).reset);
        assert!(frame(8, Some(8)).reset);
    }

    #[test]
    fn invalid_camera_values_do_not_reach_native_recording() {
        assert!(arguments([1, 1], [0.5, -0.5], 1., 0, None).is_ok());
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5001, -0.5001] {
            for jitter in [[bad, 0.], [0., bad]] {
                assert!(arguments([1280, 720], jitter, 1., 1, Some(0)).is_err());
            }
        }
        for bad in [0., -1., f32::NAN, f32::INFINITY] {
            assert!(arguments([1280, 720], [0.; 2], bad, 1, Some(0)).is_err());
        }
    }
}
