//! The only module that links NGX. Use dlss_wgpu for all native commands and extensions.
use crate::{
    Inputs,
    picture::{Arguments, Mode},
    project_id, vulkan_fault,
};
use agentengine_core::{Fault, Result};
use dlss_wgpu::{
    DlssError, DlssFeatureFlags as Flags, DlssPerfQualityMode as Quality, DlssSdk, FeatureSupport, InitializationError,
    super_resolution::{DlssSuperResolution, DlssSuperResolutionExposure, DlssSuperResolutionRenderParameters},
};
use std::{
    ops::RangeInclusive,
    sync::{Arc, Mutex},
};
use uuid::Uuid;
use wgpu::{
    Adapter, Backends, CommandBuffer, CommandEncoder, Device, DeviceDescriptor, Instance, InstanceDescriptor, Queue,
    TextureView, hal::api::Vulkan,
};

pub(super) struct Start {
    id: Uuid,
    support: FeatureSupport,
}

pub(super) struct Sdk(Arc<Mutex<DlssSdk>>);

pub(super) struct Feature {
    adapter: Adapter,
    scaler: DlssSuperResolution,
}

fn ngx(error: DlssError) -> Fault {
    let fix = match error {
        DlssError::UnableToInitializeFeature | DlssError::FeatureNotFound | DlssError::NotInitialized => {
            "Check the matching DLSS runtime beside the executable and the application UUID, or select FSR"
        }
        DlssError::OutOfDate => "Update the NVIDIA driver and DLSS runtime, or select FSR",
        DlssError::FeatureNotSupported => "Choose a supported NVIDIA Vulkan GPU and current driver, or select FSR",
        DlssError::OutOfGPUMemory => "Lower the display resolution or select FSR",
        DlssError::UnableToWriteToAppDataPath => "Provide a writable temporary directory or select FSR",
        DlssError::UnsupportedFormat | DlssError::UnsupportedInputFormat | DlssError::RWFlagMissing => {
            "Check the sampled inputs and writable RGBA16Float output, or select FSR"
        }
        _ => "Check the application UUID, NVIDIA driver and DLSS runtime, or select FSR",
    };
    Fault::new(format!("DLSS Super Resolution failed ({error})")).fix(fix)
}

fn initialization(error: InitializationError) -> Fault {
    match error {
        InitializationError::DlssError(error) => ngx(error),
        _ => vulkan_fault(error),
    }
}

pub(super) fn available() -> Result {
    Ok(())
}

pub(super) fn instance(project: Option<&str>) -> Result<(Instance, Start)> {
    let id = project_id(project)?;
    let mut support = FeatureSupport::default();
    let mut desc = InstanceDescriptor::new_without_display_handle();
    desc.backends = Backends::VULKAN;
    let instance = dlss_wgpu::create_instance(id, &desc, &mut support).map_err(initialization)?;
    if !support.super_resolution_supported {
        return Err(vulkan_fault("Required DLSS instance extensions are unavailable"));
    }
    Ok((instance, Start { id, support }))
}

impl Start {
    pub(super) fn device(
        mut self,
        adapter: &Adapter,
        desc: &DeviceDescriptor<'_>,
    ) -> Result<(Device, Queue, Result<Sdk>)> {
        // dlss_wgpu queries bufferDeviceAddress through core vkGetPhysicalDeviceFeatures2.
        const VULKAN_1_1: u32 = (1 << 22) | (1 << 12);
        {
            // SAFETY: only read version properties. No raw handles escape or are destroyed.
            #[allow(unsafe_code)]
            let raw = unsafe { adapter.as_hal::<Vulkan>() }.ok_or_else(|| vulkan_fault("Expected Vulkan"))?;
            if raw.shared_instance().instance_api_version() < VULKAN_1_1
                || raw.physical_device_capabilities().properties().api_version < VULKAN_1_1
            {
                return Err(vulkan_fault("DLSS needs Vulkan 1.1 or later"));
            }
        }
        let limits = Some(desc.required_limits.clone());
        let (device, queue) =
            dlss_wgpu::request_device(self.id, adapter, desc, &mut self.support, limits).map_err(initialization)?;
        // Reject a lost device before NGX can take its raw handle or start an update check.
        let core = device.as_core().ok_or_else(|| vulkan_fault("Expected a Vulkan device"))?;
        core.check_is_valid().map_err(vulkan_fault)?;
        let sdk = if self.support.super_resolution_supported {
            DlssSdk::new(self.id, device.clone()).map(Sdk).map_err(ngx)
        } else {
            Err(vulkan_fault("Required DLSS device extensions or features are unavailable"))
        };
        Ok((device, queue, sdk))
    }
}

impl Sdk {
    pub(super) fn prepare(
        &self,
        adapter: &Adapter,
        device: &Device,
        queue: &Queue,
        display: [u32; 2],
        mode: Mode,
    ) -> Result<(Feature, RangeInclusive<[u32; 2]>)> {
        let quality = match mode {
            Mode::Quality => Quality::Quality,
            Mode::Balanced => Quality::Balanced,
            Mode::Performance => Quality::Performance,
            Mode::UltraPerformance => Quality::UltraPerformance,
        };
        let flags = Flags::LowResolutionMotionVectors | Flags::InvertedDepth | Flags::HighDynamicRange;
        let scaler = DlssSuperResolution::new(display, quality, flags, self.0.clone(), device, queue).map_err(ngx)?;
        let range = scaler.render_resolution_range();
        Ok((Feature { adapter: adapter.clone(), scaler }, range))
    }
}

impl Feature {
    pub(super) fn live(&self, view: &TextureView) -> bool {
        // SAFETY: check for live Vulkan resources before the wrapper unwraps their handles.
        // Each guard drops before acquiring another or entering the wrapper. No handle is taken.
        #[allow(unsafe_code)]
        let texture = unsafe { view.texture().as_hal::<Vulkan>() }.is_some();
        #[allow(unsafe_code)]
        let view = unsafe { view.as_hal::<Vulkan>() }.is_some();
        texture && view
    }

    pub(super) fn render(
        &mut self,
        encoder: &mut CommandEncoder,
        inputs: &Inputs<'_>,
        exposure: &TextureView,
        output: &TextureView,
        args: Arguments,
    ) -> Result<CommandBuffer> {
        let params = DlssSuperResolutionRenderParameters {
            color: inputs.color,
            depth: inputs.depth,
            motion_vectors: inputs.vectors,
            exposure: DlssSuperResolutionExposure::Manual {
                exposure,
                exposure_scale: Some(1.),
                pre_exposure: Some(args.pre_exposure),
            },
            bias: Some(inputs.reactive),
            dlss_output: output,
            reset: args.reset,
            jitter_offset: args.jitter,
            partial_texture_size: Some(args.size),
            motion_vector_scale: Some(args.motion),
        };
        // The wrapper retains the feature and all six views on the raw command
        // buffer's completion callback, even if this camera goes away meanwhile.
        self.scaler.render(params, encoder, &self.adapter).map_err(ngx)
    }
}
