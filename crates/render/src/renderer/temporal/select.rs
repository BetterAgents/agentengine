//! A method that cannot run stays retired for the life of its view, and the view
//! is only enlarged from then on. The caller hears why once.
use super::{Fault, Gpu, Graph, Method, Picture, Pool, Result, Size, TextureView, fsr::Fsr};

pub(super) enum Failure {
    /// Nothing of this picture was recorded by the method.
    Retire(Fault),
    Fatal(Fault),
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Self::Fatal(fault)
    }
}

enum Backend {
    /// The scene as it was drawn. The resolver enlarges it.
    Spatial,
    Fsr(Box<Fsr>),
    #[cfg(test)]
    Broken(Failure),
}

impl Backend {
    fn new(gpu: &Gpu, pool: &Pool, size: Size, method: Method) -> Result<Self, Failure> {
        let name = match method {
            Method::Fsr => {
                let kernels =
                    pool.fsr.clone().expect("prepared before allocating the view").map_err(Failure::Retire)?;
                // Too large for the card, or for what is left of its memory.
                return Ok(Self::Fsr(Box::new(Fsr::new(gpu, size, kernels).map_err(Failure::Retire)?)));
            }
            Method::MetalFx => "MetalFX",
            Method::Dlss => "DLSS",
        };
        let info = gpu.adapter.get_info();
        Err(Failure::Retire(
            Fault::new(format!("{name} is unavailable on {} ({:?}) in this build", info.name, info.backend))
                .fix("Set sky.upscale to fsr or auto, or choose off for spatial enlargement"),
        ))
    }

    fn record(&mut self, gpu: &Gpu, graph: &mut Graph, picture: &Picture<'_>) -> Result<TextureView, Failure> {
        match self {
            Self::Spatial => Ok(picture.sources.color.clone()),
            Self::Fsr(fsr) => Ok(fsr.record(gpu, graph, picture)?),
            #[cfg(test)]
            Self::Broken(e) => Err(std::mem::replace(e, Failure::Fatal(Fault::new("Retried a retired method")))),
        }
    }
}

pub(super) struct Selection {
    backend: Backend,
    pub(super) warning: Option<Fault>,
}

impl Selection {
    pub(super) fn new(gpu: &Gpu, pool: &Pool, size: Size, method: Method) -> Result<Self> {
        let mut selection = Self { backend: Backend::Spatial, warning: None };
        match Backend::new(gpu, pool, size, method) {
            Ok(backend) => selection.backend = backend,
            Err(e) => selection.retire(gpu, e)?,
        }
        Ok(selection)
    }

    /// None when the picture is only enlarged.
    pub(super) fn used(&self) -> Option<Method> {
        match &self.backend {
            Backend::Spatial => None,
            Backend::Fsr(_) => Some(Method::Fsr),
            #[cfg(test)]
            Backend::Broken(_) => Some(Method::MetalFx),
        }
    }

    fn retire(&mut self, gpu: &Gpu, failure: Failure) -> Result<()> {
        let mut fault = match failure {
            Failure::Fatal(e) => return Err(e),
            Failure::Retire(e) if e.cause == agentengine_gpu::DEVICE_LOST => return Err(e),
            Failure::Retire(e) => e,
        };
        gpu.poll()?;
        // The session classifies a recoverable fallback by this prefix.
        if !fault.cause.starts_with("warning: ") {
            fault.cause.insert_str(0, "warning: ");
        }
        fault.cause.push_str(". The picture is enlarged without earlier ones");
        self.backend = Backend::Spatial;
        self.warning = Some(fault);
        Ok(())
    }

    /// The image has the size of the display, or that of the scene without a method.
    pub(super) fn record(&mut self, gpu: &Gpu, graph: &mut Graph, picture: &Picture<'_>) -> Result<TextureView> {
        match self.backend.record(gpu, graph, picture) {
            Ok(image) => Ok(image),
            Err(e) => {
                self.retire(gpu, e)?;
                Ok(picture.sources.color.clone())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::temporal::{fsr::Kernels, tests::inputs};
    use agentengine_gpu::wgpu::Limits;

    #[test]
    fn a_method_that_fails_leaves_the_drawn_scene_and_one_warning() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let size = Size { render: [17, 9], display: [34, 18] };
        let sources = inputs(&gpu, size);
        let picture = Picture {
            sources: &sources,
            jitter: [0.125, -0.375],
            index: 11,
            seconds: 0.01,
            exposure: 1.,
            depth_to_view: [-0.01, 0.1, 1., 1.],
        };
        // A card without the limits, one without the memory, and a method that is not there.
        let small = Limits { max_storage_textures_per_shader_stage: 3, ..Limits::default() };
        assert!(Kernels::refusal(&Limits { max_storage_textures_per_shader_stage: 4, ..small.clone() }).is_none());
        let refused = |fault: Fault| Pool { fsr: Some(Err(fault)), ..Default::default() };
        for (pool, method, why) in [
            (refused(Kernels::refusal(&small).unwrap()), Method::Fsr, "storage textures"),
            (refused(Fault::new("Out of Memory").fix("Close another program")), Method::Fsr, "Out of Memory"),
            (Pool::default(), Method::MetalFx, "MetalFX"),
        ] {
            let mut selection = Selection::new(&gpu, &pool, size, method)?;
            assert_eq!(selection.used(), None);
            let warning = selection.warning.take().unwrap();
            assert!(warning.cause.starts_with("warning: ") && warning.cause.contains(why), "{warning}");
            assert!(warning.cause.contains("enlarged") && !warning.fix.is_empty(), "{warning}");
            for _ in 0..2 {
                assert!(selection.record(&gpu, &mut graph, &picture)? == sources.color);
                assert!(selection.warning.take().is_none());
            }
        }
        let mut selection = Selection { backend: Backend::Spatial, warning: None };
        selection.backend = Backend::Broken(Failure::Retire(Fault::new("Failed before insertion")));
        assert_eq!(selection.used(), Some(Method::MetalFx));
        assert!(selection.record(&gpu, &mut graph, &picture)? == sources.color);
        assert_eq!(selection.used(), None);
        assert!(selection.warning.take().unwrap().cause.contains("Failed before insertion"));
        for error in [Failure::Retire(Fault::new(agentengine_gpu::DEVICE_LOST)), Fault::new("Submission failed").into()]
        {
            selection.backend = Backend::Broken(error);
            assert!(selection.record(&gpu, &mut graph, &picture).is_err());
            assert!(selection.warning.take().is_none());
        }
        Ok(())
    }
}
