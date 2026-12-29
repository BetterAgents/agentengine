//! Direction and rejection are drawn from the renderer's own textures. Only the
//! key is in canvas coordinates and only an explicit pixel request maps data.
use agentengine_core::{Color, Fault, Result, Vec2};
use agentengine_gpu::Gpu;
use agentengine_reflect::{Value, json};
use agentengine_render::{MotionReport, Renderer};
use std::time::Duration;

pub(crate) fn legend(corner: Vec2, width: f32, unit: f32, mut label: impl FnMut(&str, Vec2, f32, Color)) {
    let size = (13. * unit).min(width / 30.).clamp(6., 20.);
    let step = size * 5.;
    let entries = [
        ("Right", Color::rgb(1., 0.5, 0.15)),
        ("Left", Color::rgb(0.2, 0.63, 1.)),
        ("Up", Color::rgb(0.74, 0.45, 1.)),
        ("Down", Color::rgb(0.5, 1., 0.15)),
        ("Reject", Color::WHITE),
    ];
    for (i, (text, ink)) in entries.into_iter().enumerate() {
        let at = corner + Vec2::new(step * (0.6 + i as f32), size * 2.);
        label(text, at, size, ink);
    }
}

pub(crate) fn report(report: MotionReport, times: &[(String, Duration)]) -> Value {
    let mut ms = None;
    for (label, duration) in times {
        if matches!(label.as_str(), "motion" | "motion surfaces" | "motion rows" | "motion copies" | "motion overlay") {
            *ms.get_or_insert(0.) += duration.as_secs_f64() * 1000.;
        }
    }
    json!({
        "size":report.size, "index":report.index, "reset":report.reset, "jitter":report.jitter,
        "exposure":report.exposure, "draws":report.draws, "gpu_ms":ms,
    })
}

pub(crate) fn read(value: &mut Value, at: &Value, gpu: &Gpu, renderer: Option<&Renderer>) -> Result<()> {
    let Some(renderer) = renderer.filter(|_| value.get("motion").is_some()) else {
        return Err(Fault::new("The last picture has no motion field")
            .fix("Take a 3D picture with `shot --overlay motion`, then ask for `drawn` with `at`"));
    };
    let coordinate = |i: usize| at[i].as_u64().and_then(|n| u32::try_from(n).ok());
    let (Some(x), Some(y), Some(2)) = (coordinate(0), coordinate(1), at.as_array().map(Vec::len)) else {
        return Err(Fault::new(format!("A motion pixel needs two whole coordinates, got {at}"))
            .fix("Give `at` as [x,y] in render pixels, counting from zero at the top left"));
    };
    let p = renderer.motion_pixel(gpu, [x, y])?;
    value["motion"]["pixel"] = json!({
        "at":[x,y], "pixels":p.pixels, "reactive":p.reactive, "depth":p.depth, "color":p.color,
    });
    Ok(())
}
