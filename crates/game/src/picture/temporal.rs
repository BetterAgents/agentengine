//! Only the live main view and a deliberate series of still samples opt in.
use super::{Composed, Painter, Shot, Sight, View, scene_size};
use crate::Upscale;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, json};
use agentengine_render::{Method, Renderer, Target, Temporal, Texture, UpscaleReport};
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

/// Large enough for every step of a view that only loads its shaders.
pub(super) const LATER: [u32; 2] = [64, 36];

#[derive(Default)]
pub(super) struct Upscaling {
    /// Set only after the preceding frame made it to the window.
    presented: Option<Instant>,
    /// Independent of the window, page pictures and ordinary shots, even at the same size.
    target: Option<Texture>,
    pub(super) warning: Option<Fault>,
    /// It could not run here. The window is enlarged from several samples until another is chosen.
    pub(super) retired: Option<Method>,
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
                Upscale::Off => Upscale::Fsr,
                other => other,
            };
            return Ok(requested.temporal(size));
        }
        if !window || input == size {
            return Ok(None);
        }
        if picture.rests() {
            self.warning = picture.upscale.temporal(size).map(|_| {
                Fault::new(
                    "warning: `upscale` rests, because the function for the picture looks at the depth of the scene",
                )
                .fix("nothing, the picture is enlarged without it. Or use only `color` and `near(..).color` there")
            });
            return Ok(None);
        }
        let Some(mut request) = picture.upscale.temporal(size) else { return Ok(None) };
        if self.retired == Some(request.method) {
            return Ok(None);
        }
        request.seconds = previous.map_or(0., |at| at.elapsed().as_secs_f32());
        // A window left suspended for a long interval has no continuous exposure.
        request.cut = previous.is_none() || request.seconds > 0.25;
        Ok(Some(request))
    }

    /// The window has the full size now and can grow beyond the limit in play. A small view with
    /// the same shaders is loaded for that, because later nothing compiles.
    pub(super) fn later(&self, picture: &Composed, window: bool) -> Option<Temporal> {
        let request = picture.upscale.temporal(LATER.map(|n| 2 * n))?;
        // Also while it rests: the function can go in play.
        (window && picture.render_height != 0 && self.retired != Some(request.method)).then_some(request)
    }

    pub(super) fn target(&mut self, [width, height]: [u32; 2]) -> Result<Target> {
        if self.target.as_ref().is_none_or(|t| t.size() != [width, height]) {
            self.target = Some(Texture::target(width, height)?);
        }
        Ok(Target::Texture(self.target.as_ref().expect("created target").clone()))
    }

    pub(super) fn report(&self, report: UpscaleReport) -> Value {
        let mut value = json!({
            "requested": name(report.requested), "used": report.used.map_or("spatial", name),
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
        if report.used == Some(Method::MetalFx) {
            value["untimed"] = "MetalFX draws outside the passes that are timed, so gpu_ms is left out. Compare \
                                the time of the whole picture with that of another upscale"
                .into();
        }
        value
    }
}

/// A function that looks at the depth of the scene, which would move a little with each of several pictures, and every
/// line with it. So the window is only enlarged.
pub(super) fn rests(screen: Option<&crate::screen::Called>) -> bool {
    screen.is_some_and(|screen| screen.reads_depth)
}
impl Composed {
    pub(super) fn rests(&self) -> bool {
        rests(self.screen.as_ref())
    }
}

impl Painter {
    /// The surface has accepted this picture. Only the window updates its clock.
    pub(crate) fn presented_at(&mut self, when: Instant) {
        let views = self.views[1].iter_mut().map(|own| &mut own.upscaling);
        views.chain([&mut self.upscaling]).for_each(|one| one.presented = Some(when));
    }

    pub(crate) fn take_upscale_warning(&mut self) -> Option<Fault> {
        self.upscaling.warning.take()
    }
    /// Rooms that surfaces cannot reflect.
    pub(crate) fn take_mirror_faults(&mut self) -> Vec<Fault> {
        self.renderer.as_mut().map(Renderer::take_mirror_faults).unwrap_or_default()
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
    }
}

pub(super) fn label(report: Option<UpscaleReport>) -> String {
    let Some(report) = report else {
        return "Upscaling off. Use a smaller render height in the window or shot --settled 16.".into();
    };
    let [w, h] = report.render;
    let [x, y] = report.display;
    let method = match report.used {
        Some(method) => name(method).to_owned(),
        None => format!("enlarged ({} unavailable)", name(report.requested)),
    };
    format!("{method}  {w} x {h} to {x} x {y}  sample {}", report.samples)
}

pub(super) fn cost(report: Option<UpscaleReport>, timings: &[(String, Duration)]) -> Option<(UpscaleReport, Duration)> {
    // MetalFX draws outside the passes that are timed. A part of its cost would mislead.
    let report = report.filter(|r| r.used != Some(Method::MetalFx))?;
    let mut passes = timings
        .iter()
        .filter(|(pass, _)| pass.starts_with("FSR ") || pass == "temporal resolve")
        .map(|(_, time)| *time);
    let total = passes.next()? + passes.sum::<Duration>();
    Some((report, total))
}

#[cfg(test)]
#[test]
fn a_missing_time_on_the_card_says_why() {
    let time = |name: &str| (name.to_owned(), Duration::from_millis(2));
    let timings = [time("FSR accumulate"), time("temporal resolve"), time("solid")];
    let report =
        |used| UpscaleReport { requested: used, used: Some(used), render: [64, 36], display: [96, 54], samples: 3 };
    let told = |used| {
        let cost = cost(Some(report(used)), &timings);
        Upscaling { cost, ..Default::default() }.report(report(used))
    };
    let fsr = told(Method::Fsr);
    assert_eq!((fsr["gpu_ms"].as_f64(), fsr.get("untimed")), (Some(4.), None));
    let metalfx = told(Method::MetalFx);
    assert!(metalfx["gpu_ms"].is_null(), "{metalfx}");
    assert!(metalfx["untimed"].as_str().is_some_and(|why| why.contains("whole")), "{metalfx}");
}
