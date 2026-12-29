//! FSR 2.3.3 on wgpu 31. Source generation and host constants are from sp-fidelity.
//! Use only the six passes that consume a supplied reactive mask and exposure.
use super::{Fault, Gpu, Result};
use agentengine_gpu::{Pipeline, Pipelines, wgpu::*};
use sp_fidelity::{
    blob_accessors::fsr2_shaderblobs::fsr2_get_permutation_blob_by_index,
    fsr2::{FfxFsr2Pass as Pass, private::*},
    shaders::{FFX_WGSL_ENTRY_POINT, FfxWgslSpdPhase as Phase, FfxWgslUpscalerOptions, ffx_get_upscaler_wgsl_source},
};

pub(super) const STEPS: [(&str, Pass, Option<Phase>); 6] = [
    ("FSR luminance", Pass::ComputeLuminancePyramid, Some(Phase::Tiles)),
    ("FSR exposure", Pass::ComputeLuminancePyramid, Some(Phase::Tail)),
    ("FSR reconstruct", Pass::ReconstructPreviousDepth, None),
    ("FSR depth clip", Pass::DepthClip, None),
    ("FSR locks", Pass::Lock, None),
    ("FSR accumulate", Pass::AccumulateSharpen, None),
];

/// The narrow storage types and texture atomics are optional on all backends.
fn narrow(gpu: &Gpu) -> bool {
    use TextureFormat::*;
    use TextureFormatFeatureFlags as F;
    use TextureUsages as U;
    let has = |format, flags, usage| {
        let supported = gpu.adapter.get_texture_format_features(format);
        supported.allowed_usages.contains(U::STORAGE_BINDING | U::TEXTURE_BINDING | usage)
            && supported.flags.contains(flags)
    };
    gpu.features
        .contains(Features::TEXTURE_ATOMIC | Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES | Features::SUBGROUP)
        && has(R32Uint, F::STORAGE_ATOMIC, U::STORAGE_ATOMIC)
        && has(Rg16Float, F::STORAGE_WRITE_ONLY | F::FILTERABLE, U::RENDER_ATTACHMENT)
        && has(R16Float, F::STORAGE_READ_ONLY | F::STORAGE_WRITE_ONLY | F::FILTERABLE, U::empty())
        && has(Rg8Unorm, F::STORAGE_WRITE_ONLY | F::FILTERABLE, U::empty())
        && has(R8Unorm, F::STORAGE_READ_WRITE, U::empty())
        && has(Rgba32Float, F::STORAGE_READ_WRITE, U::COPY_DST)
}

fn source(pass: Pass, phase: Option<Phase>, core: bool) -> Result<String> {
    let mut mask = FSR2_SHADER_PERMUTATION_HDR_COLOR_INPUT
        | FSR2_SHADER_PERMUTATION_LOW_RES_MOTION_VECTORS
        | FSR2_SHADER_PERMUTATION_DEPTH_INVERTED;
    // This permutation omits the fifth storage texture (a duplicate RGB store).
    // We read RGB from the internal image. No RCAS or other sharpening pass follows.
    if pass == Pass::AccumulateSharpen {
        mask |= FSR2_SHADER_PERMUTATION_ENABLE_SHARPENING;
    }
    let options = FfxWgslUpscalerOptions {
        core_formats: core,
        buffer_atomics: core,
        no_wave_operations: core,
        spd_phase: phase,
        // In particular, no aliasing between out parameters when emitting SPIR-V.
        strict: true,
    };
    let invalid = || {
        Fault::new(format!("Cannot assemble FSR 2 {pass:?}"))
            .fix("Restore the pinned sp-fidelity version or set sky.upscale to off")
    };
    let blob = fsr2_get_permutation_blob_by_index(pass as u32, mask).map_err(|_| invalid())?;
    let mut src = ffx_get_upscaler_wgsl_source(&blob, options).ok_or_else(invalid)?;
    // Some cards cut off what a half cannot hold, instead of rounding it. The history
    // is written again in each picture, so it would grow darker until it hits the bounds.
    let half = match pass {
        Pass::DepthClip => Some(("rw_prepared_input_color", "fTonemapped")),
        Pass::AccumulateSharpen => Some(("rw_internal_upscaled_color", "fColorAndWeight")),
        _ => None,
    };
    if let Some((image, value)) = half {
        let old = format!("textureStore({image}, iPxPos, {value});");
        if !src.contains(&old) {
            return Err(invalid());
        }
        src = src.replace(&old, &format!("textureStore({image}, iPxPos, quantizeToF16({value}));"));
    }
    if pass == Pass::DepthClip {
        // At one FSR has nothing to smooth with and thin things flicker. AMD asks for 0.9 at most.
        let old = "return textureLoad(r_reactive_mask, iPxPos, 0).x;";
        if !src.contains(old) {
            return Err(invalid());
        }
        src = src.replace(old, "return min(textureLoad(r_reactive_mask, iPxPos, 0).x, 0.9);");
    }
    if core {
        // The core port widens read/write types. The host widens these remaining
        // storage views and their matching allocations together.
        for (from, to) in [("rg16float", "rgba16float"), ("r16float", "rgba16float"), ("rg8unorm", "rgba8unorm")] {
            src = src.replace(&format!("texture_storage_2d<{from},"), &format!("texture_storage_2d<{to},"));
        }
        if pass == Pass::ReconstructPreviousDepth {
            // Copy directly into R32Uint even at odd widths. Only pad the atomic
            // address, never MaxRenderSize itself (used for image bounds and UVs).
            let old = "iPxSample.y * FfxUInt32(MaxRenderSize().x)";
            if !src.contains(old) {
                return Err(invalid());
            }
            let words = COPY_BYTES_PER_ROW_ALIGNMENT / 4;
            let pitch =
                format!("iPxSample.y * ((FfxUInt32(MaxRenderSize().x) + {}u) / {words}u * {words}u)", words - 1);
            src = src.replace(old, &pitch);
        }
    }
    // With an orthographic camera Z is linear, and the width and height
    // of its frustum do not grow with distance. A negative slope selects it.
    if pass == Pass::DepthClip {
        let old = "return (fDeviceToViewDepth[1] / (fDeviceDepth - fDeviceToViewDepth[0]));";
        if !src.contains(old) {
            return Err(invalid());
        }
        src = src.replace(old, &format!(
            "if (fDeviceToViewDepth.y < 0.0) {{ return fDeviceToViewDepth.x + fDeviceToViewDepth.y * fDeviceDepth; }}\n    {old}"
        ));
        for axis in ['x', 'y'] {
            let old = format!("fNdcPos.{axis} * Z;");
            if !src.contains(&old) {
                return Err(invalid());
            }
            src = src.replace(&old, &format!("fNdcPos.{axis} * select(Z, 1.0, fDeviceToViewDepth.y < 0.0);"));
        }
    }
    Ok(src)
}

pub(in crate::renderer::temporal) struct Kernels {
    pub(super) steps: [ComputePipeline; STEPS.len()],
    pub(super) core: bool,
}

impl Kernels {
    pub(in crate::renderer::temporal) fn count(&self) -> usize {
        self.steps.len()
    }

    /// Why no card with these limits can run them.
    pub(in crate::renderer::temporal) fn refusal(limits: &Limits) -> Option<Fault> {
        (limits.max_storage_textures_per_shader_stage < 4
            || limits.max_compute_invocations_per_workgroup < 256
            || limits.max_compute_workgroup_size_x < 256)
            .then(|| {
                Fault::new("FSR 2 needs four storage textures and workgroups of 256 threads")
                    .fix("Use sky.upscale = \"off\" for spatial enlargement on this card")
            })
    }

    pub(in crate::renderer::temporal) fn load(gpu: &Gpu) -> Result<Self> {
        // Select a permutation by device capabilities before creating its pipelines.
        // In particular, preserve a device or allocation error from loading them.
        Self::make(gpu, !narrow(gpu))
    }

    pub(in crate::renderer::temporal) fn make(gpu: &Gpu, core: bool) -> Result<Self> {
        let mut list = Pipelines::default();
        for (name, pass, phase) in STEPS {
            let src = source(pass, phase, core)?;
            let module = naga::front::wgsl::parse_str(&src).map_err(|e| {
                Fault::new(format!("{name}: {}", e.emit_to_string(&src)))
                    .fix("Restore the pinned sp-fidelity version or set sky.upscale to off")
            })?;
            let module = gpu.module(name, module);
            list.declare_prepared(name, name, &module, move |device, module, cache| {
                Pipeline::Compute(device.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(name),
                    layout: None,
                    module,
                    entry_point: Some(FFX_WGSL_ENTRY_POINT),
                    compilation_options: Default::default(),
                    cache,
                }))
            })?;
        }
        list.load(gpu)?;
        let steps = STEPS.map(|(name, ..)| {
            let Ok(Pipeline::Compute(step)) = list.get(name) else { unreachable!() };
            step.clone()
        });
        Ok(Self { steps, core })
    }
}

#[test]
fn strict_permutations_fit_four_storage_textures() -> Result<()> {
    use naga::{ImageClass, TypeInner, valid::*};
    let slots = [
        &[0, 64, 65, 66, 67, 128, 129, 193][..],
        &[0, 64, 66, 67, 128, 129, 193],
        &[0, 1, 2, 3, 64, 65, 66, 67, 128],
        &[0, 1, 2, 3, 4, 5, 6, 7, 9, 64, 65, 128, 193],
        &[0, 64, 65, 128],
        &[0, 1, 2, 3, 4, 5, 8, 10, 64, 65, 67, 68, 128, 193],
    ];
    for core in [false, true] {
        for ((name, pass, phase), expected) in STEPS.into_iter().zip(slots) {
            let text = source(pass, phase, core)?;
            let module = naga::front::wgsl::parse_str(&text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&text)));
            let info = Validator::new(ValidationFlags::all(), Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name} core={core} {}", e.emit_to_string(&text)));
            let entry = info.get_entry_point(0);
            let mut slots = vec![];
            let mut storage = 0;
            for (handle, var) in module.global_variables.iter() {
                if let Some(binding) = var.binding
                    && !entry[handle].is_empty()
                {
                    assert_eq!(binding.group, 0);
                    slots.push(binding.binding);
                    if matches!(module.types[var.ty].inner, TypeInner::Image { class: ImageClass::Storage { .. }, .. })
                    {
                        storage += 1;
                    }
                }
            }
            slots.sort_unstable();
            assert_eq!(slots, expected, "{name} core={core}");
            assert!(storage <= 4, "{name} uses {storage} storage textures");
            assert!(module.entry_points[0].workgroup_size.into_iter().product::<u32>() <= 256);
        }
    }
    Ok(())
}
