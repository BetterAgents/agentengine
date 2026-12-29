//! One scaler per camera. The temporal runner owns selection and same-picture FSR fallback.
use super::{
    Picture, Size,
    select::{Failure, retire_dlss as retire},
};
use agentengine_core::{Fault, Result};
use agentengine_gpu::{Gpu, Graph, Submission, dlss};
use std::sync::Weak;
use wgpu::TextureView;

fn check(gpu: &Gpu) -> Result {
    gpu.check()?;
    // wgpu can mark the device lost before the asynchronous loss callback reaches Gpu.
    if gpu.device.as_core().is_some_and(|device| !device.is_valid()) {
        return Err(Fault::new(agentengine_gpu::DEVICE_LOST).fix("Recreate the device and its resources"));
    }
    Ok(())
}

struct Pending {
    recording: Weak<()>,
    submission: Submission,
}

impl Pending {
    fn capture(graph: &mut Graph) -> Self {
        Self { recording: graph.recording(), submission: graph.submission() }
    }

    fn check(self) -> Result {
        if self.recording.upgrade().is_some() {
            return Err(Fault::new("The previous DLSS picture is still being recorded")
                .fix("Give overlapping views separate scalers or use FSR"));
        }
        if !self.submission.submitted() {
            return Err(Fault::new("The previous DLSS recording never reached the queue")
                .fix("Use FSR until a new DLSS scaler is prepared during loading"));
        }
        Ok(())
    }
}

pub(super) struct Backend {
    scaler: Option<Box<dlss::Scaler>>,
    pending: Option<Pending>,
}

fn during_load(size: Size, sealed: bool, create: impl FnOnce() -> Result<dlss::Scaler>) -> Result<dlss::Scaler> {
    if sealed {
        return Err(Fault::new(format!("No prepared DLSS scaler for {:?} to {:?}", size.render, size.display))
            .fix("Load this view and size before finish_loading, or use FSR"));
    }
    create()
}

impl Backend {
    pub(super) fn new(gpu: &Gpu, size: Size, sealed: bool) -> Result<Self, Failure> {
        check(gpu)?;
        let session = gpu.dlss().map_err(|fault| retire(gpu, fault))?;
        let scaler = during_load(size, sealed, || session.prepare(size.render, size.display));
        // Context creation itself submits work. Check even if the scale was refused afterwards.
        check(gpu)?;
        let scaler = scaler.map_err(|fault| retire(gpu, fault))?;
        Ok(Self { scaler: Some(Box::new(scaler)), pending: None })
    }

    pub(super) fn record(
        &mut self,
        gpu: &Gpu,
        graph: &mut Graph,
        picture: &Picture<'_>,
    ) -> Result<TextureView, Failure> {
        check(gpu)?;
        // Every early return retires this scaler. Reset alone cannot recover an abandoned native write.
        let mut scaler = self.scaler.take().ok_or_else(|| {
            retire(gpu, Fault::new("This DLSS scaler was retired").fix("Use FSR until the next load"))
        })?;
        if let Some(pending) = self.pending.take() {
            pending.check().map_err(|fault| retire(gpu, fault))?;
        }
        let sources = picture.sources;
        let inputs = dlss::Inputs {
            color: &sources.color,
            depth: &sources.depth,
            vectors: &sources.vectors,
            reactive: &sources.reactive,
            jitter: picture.jitter,
            pre_exposure: picture.exposure,
            index: picture.index,
        };
        let pending = Pending::capture(graph);
        // SAFETY: motion has fully written these private whole views. The wrapper retains them
        // through completion. The two buffers stay adjacent in one submission.
        // Pending rules out reusing an output from an abandoned recording.
        #[allow(unsafe_code)]
        let recorded = unsafe { scaler.record(&gpu.device, &mut graph.encoder, inputs) };
        check(gpu)?;
        let (commands, output) = recorded.map_err(|fault| retire(gpu, fault))?;
        graph.insert(gpu, commands);
        // A failure while finishing the preceding encoder cannot be replayed by FSR.
        check(gpu)?;
        self.pending = Some(pending);
        self.scaler = Some(scaler);
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resize_after_loading_never_starts_a_new_scaler() {
        let size = Size { render: [320, 180], display: [640, 360] };
        let Err(reason) = during_load(size, true, || panic!("late native setup")) else {
            panic!("a sealed renderer needs the prewarmed fallback")
        };
        assert!(reason.fix.contains("finish_loading") && reason.fix.contains("FSR"));
        let Err(refused) = during_load(size, false, || Err(Fault::new("refused"))) else {
            panic!("an initialization error must reach selection")
        };
        assert_eq!(refused.cause, "refused");
    }

    #[test]
    fn a_scaler_requires_a_closed_and_submitted_recording() -> Result {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let interrupted = Pending::capture(&mut graph);
        assert!(Pending::capture(&mut graph).check().is_err());
        graph.begin(&gpu);
        assert!(interrupted.check().is_err());

        let submitted = Pending::capture(&mut graph);
        let buffer = gpu.device.create_command_encoder(&Default::default()).finish();
        graph.insert(&gpu, buffer);
        assert!(submitted.recording.ptr_eq(&graph.recording()));
        assert!(!submitted.submission.submitted());
        drop(graph.submit(&gpu)?);
        submitted.check()?;
        let abandoned = Pending::capture(&mut graph);
        drop(graph);
        assert!(abandoned.check().is_err());
        Ok(())
    }

    #[test]
    fn device_loss_is_fatal_even_before_discovery() -> Result {
        let gpu = Gpu::headless()?;
        gpu.device.destroy();
        let size = Size { render: [320, 180], display: [640, 360] };
        let Err(Failure::Fatal(fault)) = Backend::new(&gpu, size, false) else {
            panic!("a lost device cannot run the FSR fallback")
        };
        assert_eq!(fault.cause, agentengine_gpu::DEVICE_LOST);
        Ok(())
    }

    #[test]
    fn an_ordinary_device_never_starts_a_native_session() -> Result {
        let gpu = Gpu::headless()?;
        let before = gpu.pipelines_made();
        let size = Size { render: [320, 180], display: [640, 360] };
        let Err(Failure::Retire(fault)) = Backend::new(&gpu, size, false) else {
            panic!("expected recoverable DLSS rejection")
        };
        assert!(fault.cause.contains("DLSS"));
        assert!(fault.cause.contains("Using FSR"));
        assert!(fault.cause.contains(&gpu.adapter.get_info().name));
        assert!(fault.fix.contains("FSR"));
        if let Err(reason) = dlss::available() {
            assert!(fault.cause.contains(&reason.cause));
            assert_eq!(fault.fix, reason.fix);
        }
        assert_eq!(gpu.pipelines_made(), before);
        gpu.check()
    }
}
