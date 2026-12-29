//! Ray queries are experimental. An ordinary window or headless device never requests them.
use super::*;

impl Gpu {
    /// As [`Self::headless`], opting into experimental ray queries where supported.
    pub fn with_rays() -> Result<Self> {
        Self::open_with_rays(Self::instance(), None)
    }

    /// As [`Self::for_window`], opting into ray queries. Create the surface once,
    /// so a failed request can fall back without consuming the window twice.
    pub fn for_window_with_rays<'a>(window: impl Into<SurfaceTarget<'a>>) -> Result<(Self, Surface<'a>)> {
        Self::window(window, true)
    }

    /// Open a device for the surface with experimental ray queries if possible.
    /// On other cards drawing still works. [`Self::can_trace`] tells why rays are off.
    pub fn open_with_rays(instance: Instance, surface: Option<&Surface<'_>>) -> Result<Self> {
        match Self::request(instance.clone(), surface, true) {
            Ok(gpu) => Ok(gpu),
            Err(reason) => {
                // A driver can advertise ray queries but fail to open a device with them.
                let mut gpu = Self::request(instance, surface, false)?;
                gpu.trace_failure = Some(
                    Fault::new(format!("Cannot open a ray query device: {}", reason.cause))
                        .fix("Update the graphics driver or leave out rays to use ordinary lighting"),
                );
                Ok(gpu)
            }
        }
    }

    /// Whether this device can run shaders with ray queries.
    pub fn can_trace(&self) -> Result<()> {
        if self.features.contains(Features::EXPERIMENTAL_RAY_QUERY) {
            return limits(&self.device.limits());
        }
        if let Some(reason) = &self.trace_failure {
            return Err(reason.clone());
        }
        if self.adapter.features().contains(Features::EXPERIMENTAL_RAY_QUERY) {
            return Err(Fault::new("Ray queries were not requested when opening the device")
                .fix("Set rays = {} on the sky before starting, or open the device with Gpu::with_rays or Gpu::open_with_rays"));
        }
        let info = self.adapter.get_info();
        let fix = match info.backend {
            Backend::Metal => "Use macOS 15 or later and a GPU in the Apple6 family or newer",
            Backend::Dx12 => {
                "Use a Direct3D 12 tier 1.1 ray tracing card, a current driver and the DXC compiler (dxcompiler.dll)"
            }
            Backend::Vulkan => "Use a Vulkan card and driver with VK_KHR_ray_query and VK_KHR_acceleration_structure",
            _ => "Use a device with ray queries on Metal, Direct3D 12 or Vulkan",
        };
        Err(Fault::new(format!("{} ({:?}, {}) offers no ray queries", info.name, info.backend, info.driver)).fix(fix))
    }
}

fn limits(limits: &Limits) -> Result<()> {
    if limits.max_acceleration_structures_per_shader_stage == 0
        || limits.max_tlas_instance_count == 0
        || limits.max_blas_geometry_count == 0
        || limits.max_blas_primitive_count == 0
    {
        return Err(Fault::new("The device cannot bind and build a ray scene with even one triangle")
            .fix("Update the graphics driver or leave out rays to use ordinary lighting"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_device_never_enables_ray_queries() -> Result<()> {
        let gpu = Gpu::headless()?;
        let ordinary = Gpu::descriptor(&gpu.adapter, false);
        assert!(!ordinary.required_features.contains(Features::EXPERIMENTAL_RAY_QUERY));
        assert_eq!(ordinary.required_limits.max_tlas_instance_count, 0);
        let reason = gpu.can_trace().unwrap_err();
        assert!(!reason.fix.is_empty());
        if gpu.adapter.features().contains(Features::EXPERIMENTAL_RAY_QUERY) {
            assert!(reason.cause.contains("not requested"));
            assert!(Gpu::descriptor(&gpu.adapter, true).required_features.contains(Features::EXPERIMENTAL_RAY_QUERY));
        }
        assert!(limits(&Limits::default()).is_err());
        gpu.check()
    }
}
