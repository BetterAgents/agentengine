//! Only the live main view and a deliberate series of still samples opt in.
use super::{Composed, Painter, Shot, Sight, View, scene_size};
use crate::Upscale;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, json};
use agentengine_render::{Method, Target, Temporal, Texture, UpscaleReport};
use std::time::{Duration, Instant};

impl Shot {
    pub(crate) fn check_settled(&self) -> Result<()> {
        let Some(samples) = self.settled else { return Ok(()) };
        if !(1..=64).contains(&samples) {
            return Err(Fault::new(format!("Invalid settled sample count {samples}"))
                .fix("Use a whole number from 1 to 64, such as `shot --settled 16`"));
        }
        if self.fine != 1 {
            return Err(Fault::new("A shot cannot combine --fine and --settled")
                .fix("Take a separate shot with each option to compare them"));
        }
        if matches!(self.sight, Sight::Alone(_)) {
            return Err(Fault::new("A settled shot needs a 3D view of the scene")
                .fix("Use `shot --view game --settled 16` or leave out --settled"));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Upscaling {
    /// Set only after the preceding frame made it to the window.
    presented: Option<Instant>,
    /// Independent of the window, page pictures and ordinary shots, even at the same size.
    target: Option<Texture>,
    pub(super) warning: Option<Fault>,
    pub(super) cost: Option<(UpscaleReport, Duration)>,
}

impl Upscaling {
    pub(super) fn choose(&mut self, picture: &Composed, window: bool) -> Result<Option<Temporal>> {
        let previous = if window { self.presented.take() } else { None };
        let size = picture.size;
        let input = scene_size(size, picture.render_height);
        if picture.settled.is_some() {
            if picture.eye.is_none() || picture.lit.is_none() {
                return Err(Fault::new("A flat picture cannot be settled")
                    .fix("Choose a 3D camera with a smaller render_height or leave out --settled"));
            }
            if size == input {
                return Err(Fault::new(format!("A settled shot needs a 3D view smaller than {} by {}", size[0], size[1]))
                    .fix("Set sky.render_height above zero and below the shot height, or increase --size beyond the chosen render height"));
            }
            let requested = match picture.upscale {
                Upscale::Off => Upscale::Auto,
                other => other,
            };
            return Ok(requested.temporal(size));
        }
        if !window || input == size {
            return Ok(None);
        }
        let Some(mut request) = picture.upscale.temporal(size) else { return Ok(None) };
        request.seconds = previous.map_or(0., |at| at.elapsed().as_secs_f32());
        // A window left suspended for a long interval has no continuous exposure.
        request.cut = previous.is_none() || request.seconds > 0.25;
        Ok(Some(request))
    }

    pub(super) fn target(&mut self, [width, height]: [u32; 2]) -> Result<Target> {
        if self.target.as_ref().is_none_or(|t| t.size() != [width, height]) {
            self.target = Some(Texture::target(width, height)?);
        }
        Ok(Target::Texture(self.target.as_ref().expect("created target").clone()))
    }

    pub(super) fn report(&self, report: UpscaleReport) -> Value {
        let mut value = json!({
            "requested": name(report.requested), "used": name(report.used),
            "render": report.render, "display": report.display,
            "samples": report.samples, "reset": report.samples == 1,
        });
        if let Some((previous, elapsed)) = self.cost
            && previous.used == report.used
            && previous.render == report.render
            && previous.display == report.display
        {
            value["gpu_ms"] = (elapsed.as_secs_f64() * 1000.).into();
        }
        value
    }
}

impl Painter {
    /// The surface has accepted this picture. Only the window updates its clock.
    pub(crate) fn presented_at(&mut self, when: Instant) {
        self.upscaling.presented = Some(when);
    }

    pub(crate) fn take_upscale_warning(&mut self) -> Option<Fault> {
        self.upscaling.warning.take()
    }
}

pub(super) fn sample(view: &mut View, index: u32) {
    if let Some(temporal) = &mut view.environment.temporal {
        temporal.cut = index == 0;
        // All the samples are of the same instant. Never use elapsed wall time here.
        temporal.seconds = 0.;
    }
}

fn name(method: Method) -> &'static str {
    match method {
        Method::Fsr => "fsr",
        Method::MetalFx => "metalfx",
        Method::Dlss => "dlss",
    }
}

pub(super) fn label(report: Option<UpscaleReport>) -> String {
    let Some(report) = report else {
        return "Upscaling off. Use a smaller render height in the window or shot --settled 16.".into();
    };
    let [w, h] = report.render;
    let [x, y] = report.display;
    let method = if report.requested == report.used {
        name(report.used).to_owned()
    } else {
        format!("{} ({} unavailable)", name(report.used), name(report.requested))
    };
    format!("{method}  {w} x {h} to {x} x {y}  sample {}", report.samples)
}

pub(super) fn cost(report: Option<UpscaleReport>, timings: &[(String, Duration)]) -> Option<(UpscaleReport, Duration)> {
    let report = report?;
    let mut passes = timings
        .iter()
        .filter(|(pass, _)| pass.starts_with("FSR ") || pass == "temporal resolve")
        .map(|(_, time)| *time);
    let total = passes.next()? + passes.sum::<Duration>();
    Some((report, total))
}
