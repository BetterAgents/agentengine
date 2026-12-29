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

    /// Whether this block sends a new ray, itself or in a function that it calls.
    fn sends(block: &naga::Block, module: &naga::Module) -> bool {
        use naga::{RayQueryFunction, Statement as S};
        block.iter().any(|statement| match statement {
            S::RayQuery { fun, .. } => matches!(fun, RayQueryFunction::Initialize { .. }),
            S::Call { function, .. } => sends(&module.functions[*function].body, module),
            S::Block(b) => sends(b, module),
            S::If { accept, reject, .. } => sends(accept, module) || sends(reject, module),
            S::Loop { body, continuing, .. } => sends(body, module) || sends(continuing, module),
            S::Switch { cases, .. } => cases.iter().any(|c| sends(&c.body, module)),
            _ => false,
        })
    }

    /// Whether something in this block of a loop leaves the loop.
    fn leaves(block: &naga::Block, in_other: bool) -> bool {
        use naga::Statement as S;
        block.iter().any(|statement| match statement {
            S::Break => !in_other,
            S::Return { .. } | S::Kill => true,
            S::Block(b) => leaves(b, in_other),
            S::If { accept, reject, .. } => leaves(accept, in_other) || leaves(reject, in_other),
            S::Loop { body, continuing, .. } => leaves(body, true) || leaves(continuing, true),
            S::Switch { cases, .. } => cases.iter().any(|c| leaves(&c.body, true)),
            _ => false,
        })
    }

    /// `i < 4` at the start of a `for`, with a number that is the same for all.
    fn counts(statement: &naga::Statement, function: &naga::Function) -> bool {
        use naga::{BinaryOperator as B, Expression as E, Statement as S};
        let S::If { condition, accept, reject } = statement else { return false };
        let E::Binary { op, left, right } = function.expressions[*condition] else { return false };
        accept.is_empty()
            && matches!(reject[..], [S::Break])
            && matches!(op, B::Less | B::LessEqual | B::Greater | B::GreaterEqual)
            && matches!(function.expressions[left], E::Load { .. })
            && matches!(function.expressions[right], E::Literal(_) | E::Constant(_) | E::Override(_))
    }

    /// The first loop that sends rays and that one ray can leave before the others.
    fn uneven(block: &naga::Block, function: &naga::Function, module: &naga::Module) -> Option<naga::Span> {
        use naga::Statement as S;
        let inside = |b| uneven(b, function, module);
        block.span_iter().find_map(|(statement, span)| match statement {
            S::Loop { body, continuing, break_if } => {
                let mut rest = body.clone();
                if let Some(i) = body.iter().position(|s| !matches!(s, S::Emit(_)))
                    && counts(&body[i], function)
                {
                    rest.cull(..=i);
                }
                let early = break_if.is_some() || leaves(&rest, false) || leaves(continuing, false);
                (early && (sends(body, module) || sends(continuing, module)))
                    .then_some(*span)
                    .or_else(|| inside(body))
                    .or_else(|| inside(continuing))
            }
            S::Block(b) => inside(b),
            S::If { accept, reject, .. } => inside(accept).or_else(|| inside(reject)),
            S::Switch { cases, .. } => cases.iter().find_map(|c| inside(&c.body)),
            _ => None,
        })
    }

    fn first_uneven(module: &naga::Module) -> Option<naga::Span> {
        let entries = module.entry_points.iter().map(|e| &e.function);
        module.functions.iter().map(|(_, f)| f).chain(entries).find_map(|f| uneven(&f.body, f, module))
    }

    /// On an M5 Pro a loop that some rays left before others gave wrong hits to 32 neighbours at once, in one of
    /// eight pictures. With as many rounds for all, 2000 pictures were right. No picture tells that reliably.
    #[test]
    fn no_ray_leaves_a_loop_before_the_others() -> Result<()> {
        let mut asking = Vec::new();
        for (name, _) in crate::LIBRARY.iter().filter(|(name, _)| !name.contains('/')) {
            let read = crate::reflect(name)?;
            if read.source.contains("rayQueryInitialize") {
                let place = first_uneven(&read.module).map(|span| span.location(&read.source));
                assert!(place.is_none(), "{name}: {place:?} of the text with its includes");
                asking.push(*name);
            }
        }
        assert!(asking.contains(&"ray_scene.wgsl") && asking.contains(&"ray_probes.wgsl"), "{asking:?}");

        let trace = crate::compose("include/trace_scene.wgsl")?;
        for (body, right) in [
            ("for (var i = 0u; i < 4u; i++) { hit = trace(at, way, 9.0); if !hit.back { break; } }", false),
            ("for (var i = 0u; i < 4u; i++) { hit = trace(at, way, 9.0); if !hit.back { return hit; } }", false),
            ("while hit.back { hit = trace(at, way, 9.0); }", false),
            ("loop { hit = trace(at, way, 9.0); continuing { break if !hit.back; } }", false),
            ("for (var i = 0u; i < 4u; i++) { if hit.back { continue; } hit = trace(at, way, 9.0); }", true),
            ("hit = trace(at, way, 9.0); for (var i = 0u; i < 4u; i++) { if hit.back { break; } }", true),
        ] {
            let text =
                format!("{trace}\nfn ask(at: vec3f, way: vec3f) -> RayHit {{ var hit: RayHit; {body} return hit; }}");
            let module = naga::front::wgsl::parse_str(&text).unwrap_or_else(|e| panic!("{body}: {e}"));
            assert_eq!(first_uneven(&module).is_none(), right, "{body}");
        }
        Ok(())
    }
}
