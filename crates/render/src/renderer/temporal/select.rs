//! A backend stays retired for the life of a view. Ordinary GPU errors propagate.
//! Only an explicit pre-insertion rejection can use this frame's FSR fallback.
use super::{Fault, Gpu, Graph, Method, Picture, Result, Size, TextureView};

pub(super) enum Failure {
    Retire(Fault),
    Fatal(Fault),
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Self::Fatal(fault)
    }
}

enum Backend {
    Fsr,
    #[cfg(test)]
    Broken(Failure),
}

impl Backend {
    fn new(gpu: &Gpu, _size: Size, method: Method) -> Result<Self, Failure> {
        let name = match method {
            Method::Fsr => return Ok(Self::Fsr),
            Method::MetalFx => "MetalFX",
            Method::Dlss => "DLSS",
        };
        let info = gpu.adapter.get_info();
        Err(Failure::Retire(
            Fault::new(format!(
                "{name} is unavailable on {} ({:?}) in this build, using FSR 2",
                info.name, info.backend
            ))
            .fix("Set sky.upscale to fsr or auto, or choose off for spatial enlargement"),
        ))
    }

    fn record(
        &mut self,
        _gpu: &Gpu,
        _graph: &mut Graph,
        _picture: &Picture<'_>,
    ) -> Result<Option<TextureView>, Failure> {
        match self {
            Self::Fsr => Ok(None),
            #[cfg(test)]
            Self::Broken(e) => Err(std::mem::replace(e, Failure::Fatal(Fault::new("Retried a retired backend")))),
        }
    }
}

pub(super) struct Selection {
    backend: Backend,
    /// Offset from the presented sample sequence when switching halfway through a run.
    start: u32,
    pub(super) warning: Option<Fault>,
}

impl Selection {
    pub(super) fn new(gpu: &Gpu, size: Size, method: Method) -> Result<Self> {
        let mut selection = Self { backend: Backend::Fsr, start: 0, warning: None };
        match Backend::new(gpu, size, method) {
            Ok(backend) => selection.backend = backend,
            Err(e) => selection.retire(gpu, e, 0)?,
        }
        Ok(selection)
    }

    pub(super) fn used(&self) -> Method {
        match &self.backend {
            Backend::Fsr => Method::Fsr,
            #[cfg(test)]
            Backend::Broken(_) => Method::MetalFx,
        }
    }

    fn retire(&mut self, gpu: &Gpu, failure: Failure, index: u32) -> Result<()> {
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
        self.backend = Backend::Fsr;
        self.start = index;
        self.warning = Some(fault);
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        picture: &mut Picture<'_>,
    ) -> Result<Option<TextureView>> {
        if picture.index == 0 {
            self.start = 0;
        }
        match self.backend.record(gpu, graph, picture) {
            Ok(Some(image)) => return Ok(Some(image)),
            Ok(None) => (),
            Err(e) => self.retire(gpu, e, picture.index)?,
        }
        // Keep the geometry shift that was actually used for this input. Change
        // only which history to read and whether the upscaler should reset.
        picture.index = picture.index.wrapping_sub(self.start);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::temporal::tests::inputs;

    #[test]
    fn fallback_uses_drawn_shift_and_restarts_both_history_sides() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let size = Size { render: [17, 9], display: [34, 18] };
        let sources = inputs(&gpu, size);
        let mut picture = Picture {
            sources: &sources,
            jitter: [0.125, -0.375],
            index: 11,
            seconds: 0.01,
            exposure: 1.,
            depth_to_view: [-0.01, 0.1, 1., 1.],
        };
        let mut selection = Selection::new(&gpu, size, Method::Fsr)?;
        let fault = Fault::new("Failed before insertion").fix("Choose FSR");
        selection.backend = Backend::Broken(Failure::Retire(fault));
        assert!(selection.record(&gpu, &mut graph, &mut picture)?.is_none());
        assert_eq!(picture.index, 0);
        assert_eq!(picture.jitter, [0.125, -0.375]);
        assert_eq!(selection.used(), Method::Fsr);
        let warning = Fault::new("warning: Failed before insertion").fix("Choose FSR");
        assert_eq!(selection.warning.take(), Some(warning.clone()));
        for (index, expected) in [(12, 1), (13, 2), (0, 0), (1, 1)] {
            picture.index = index;
            assert!(selection.record(&gpu, &mut graph, &mut picture)?.is_none());
            assert_eq!(picture.index, expected);
            assert!(selection.warning.take().is_none());
        }
        selection.retire(&gpu, Failure::Retire(warning.clone()), 3)?;
        assert_eq!(selection.warning.take(), Some(warning));
        for error in [Failure::Retire(Fault::new(agentengine_gpu::DEVICE_LOST)), Fault::new("Submission failed").into()]
        {
            selection.backend = Backend::Broken(error);
            assert!(selection.record(&gpu, &mut graph, &mut picture).is_err());
            assert!(selection.warning.take().is_none());
        }
        Ok(())
    }
}
