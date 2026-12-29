//! The inspection image comes from the primary ray pass itself. It needs no extra readback.
use agentengine_reflect::{Value, json};
use agentengine_render::RayMirrorReport;
use std::time::Duration;

pub(crate) fn report(r: &RayMirrorReport, times: &[(String, Duration)]) -> Value {
    let mut value = json!({
        "ready": r.fault.is_none(),
        "size": r.size,
        "samples": r.samples,
        "screen": r.screen,
        "inspection": r.inspection,
        "draws": r.draws,
        "direct_triangles": r.triangles,
        "texture_bytes": r.bytes,
    });
    if let Some(fault) = &r.fault {
        value["fault"] = json!({"cause": fault.cause, "fix": fault.fix});
    } else {
        let mut total = Duration::ZERO;
        for (pass, key) in [("ray mirror surface", "surface_ms"), ("ray mirror", "trace_ms")] {
            let spent = times.iter().filter(|(name, _)| name == pass);
            if let Some(time) = spent.map(|(_, time)| *time).reduce(|a, b| a + b) {
                value[key] = (time.as_secs_f64() * 1000.).into();
                total += time;
            }
        }
        if value.get("surface_ms").is_some() && value.get("trace_ms").is_some() {
            value["last_gpu_ms"] = (total.as_secs_f64() * 1000.).into();
        }
    }
    value
}

#[test]
fn only_the_two_extra_passes_count_and_a_fallback_has_no_price_from_an_older_picture() {
    let times = [
        ("ray mirror surface".to_owned(), Duration::from_millis(1)),
        ("ray mirror".to_owned(), Duration::from_millis(2)),
        ("polish".to_owned(), Duration::from_millis(5)),
    ];
    let mut view = RayMirrorReport::default();
    assert_eq!(report(&view, &times)["last_gpu_ms"], 3.);
    assert!(report(&view, &[]).get("last_gpu_ms").is_none());
    view.fault = Some(agentengine_core::Fault::new("Missing pipeline").fix("Load it first"));
    let fallback = report(&view, &times);
    assert_eq!(fallback["fault"]["fix"], "Load it first");
    assert!(fallback.get("last_gpu_ms").is_none());
}
