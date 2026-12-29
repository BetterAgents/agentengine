//! Super Resolution on the same Vulkan device that draws the scene.
use agentengine_core::{Fault, Result};
use wgpu::{Adapter, Backends, Device, DeviceDescriptor, DeviceType, Queue, Surface, SurfaceTarget, TextureUsages};

#[cfg_attr(
    all(
        feature = "dlss",
        any(target_os = "windows", target_os = "linux"),
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    path = "vulkan.rs"
)]
mod driver;
mod picture;
#[cfg(any(
    test,
    all(
        feature = "dlss",
        any(target_os = "windows", target_os = "linux"),
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
fn project_id(raw: Option<&str>) -> Result<uuid::Uuid> {
    let fix = "Set AGENTENGINE_DLSS_APP_ID to the application's stable nonzero UUID before starting, or use FSR";
    let raw = raw.ok_or_else(|| Fault::new("Missing DLSS application UUID").fix(fix))?;
    uuid::Uuid::try_parse(raw)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| Fault::new("Invalid DLSS application UUID").fix(fix))
}

pub use picture::{Inputs, Scaler};

/// Check build support without creating an instance or contacting NGX.
pub fn available() -> Result {
    driver::available()
}

/// A successful device request can still report an unavailable NGX runtime.
/// Keep this device and use the ordinary renderer in that case.
pub struct Opened<'a> {
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
    pub surface: Option<Surface<'a>>,
    pub session: Result<Session>,
}

/// Shared by the scalers on one device.
pub struct Session {
    sdk: driver::Sdk,
    adapter: Adapter,
    device: Device,
    queue: Queue,
}

/// Only for an explicit DLSS request, before creating any renderer resources.
/// Pass the application's stable project UUID and the normal descriptor builder.
/// Retain a copy of the window for ordinary device selection on failure.
pub async fn open<'a>(
    project: Option<&str>,
    window: Option<SurfaceTarget<'a>>,
    descriptor: impl FnOnce(&Adapter) -> DeviceDescriptor<'static>,
) -> Result<Opened<'a>> {
    let (instance, start) = driver::instance(project)?;
    let surface = window.map(|window| instance.create_surface(window)).transpose().map_err(vulkan_fault)?;
    let adapter = instance
        .enumerate_adapters(Backends::VULKAN)
        .await
        .into_iter()
        .filter(|adapter| {
            let info = adapter.get_info();
            info.backend == wgpu::Backend::Vulkan
                && info.vendor == 0x10de
                && info.device_type != DeviceType::Cpu
                && surface.as_ref().is_none_or(|s| {
                    if !adapter.is_surface_supported(s) {
                        return false;
                    }
                    let caps = s.get_capabilities(adapter);
                    !caps.formats.is_empty() && caps.usages.contains(TextureUsages::RENDER_ATTACHMENT)
                })
        })
        .max_by_key(|adapter| adapter.get_info().device_type == DeviceType::DiscreteGpu)
        .ok_or_else(|| vulkan_fault("No compatible NVIDIA Vulkan adapter for this view"))?;
    // Opening from HAL skips wgpu's ordinary descriptor validation and default feature level.
    let mut desc = descriptor(&adapter);
    let mut checked = desc.map_label(|label| label.map(std::borrow::Cow::Borrowed));
    let core = adapter.as_core().ok_or_else(|| vulkan_fault("Missing Vulkan adapter"))?;
    core.validate_device_descriptor(&mut checked).map_err(vulkan_fault)?;
    desc.required_features = checked.required_features;
    desc.required_limits = checked.required_limits;

    let (device, queue, sdk) = start.device(&adapter, &desc)?;
    let session =
        sdk.map(|sdk| Session { sdk, adapter: adapter.clone(), device: device.clone(), queue: queue.clone() });
    Ok(Opened { adapter, device, queue, surface, session })
}

fn vulkan_fault(error: impl std::fmt::Display) -> Fault {
    Fault::new(format!("DLSS Vulkan initialization failed ({error})"))
        .fix("Use a supported NVIDIA GPU with a current Vulkan driver, or select FSR")
}

#[cfg(test)]
mod tests;
