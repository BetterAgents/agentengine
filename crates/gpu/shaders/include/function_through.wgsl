// What a surface function that uses `look.alpha` leaves of itself. The render crate adds `ae_alpha()`, `ae_bend()` and
// `ae_cut()`, which say what stands in the `Look`.
#include "function_sides.wgsl"

// The surface in its light, and as its alpha how much it hides. That holds for its highlights and its own light too, so
// that at 0 nothing is left of it.
fn ae_seen(at: Point, look: Look) -> SurfaceLight {
    let wanted = ae_finite(vec3f(ae_alpha(look), ae_cut(look), 0.0));
    let change = max(abs(dpdxFine(wanted.y)) + abs(dpdyFine(wanted.y)), 1e-9);
    var out = ae_surface(at, look);
    // The edge of a hole is as wide as a pixel. Where nothing is cut this changes nothing.
    out.alpha = saturate(wanted.x) * (1.0 - saturate(wanted.y / change));
    return out;
}
