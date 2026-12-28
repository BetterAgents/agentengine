//! All differences are in display RGB bytes. A moving view is compared to its own
//! reference before looking for change from the previous view. Ordinary movement,
//! including a newly revealed edge, should also occur in the reference.
use super::{Rect, View};
use crate::pictures::Picture;
use crate::problem::{Problem, Result};
use serde_json::{Value, json};

fn inside([left, top, w, h]: Rect, x: u32, y: u32) -> bool {
    (left..left + w).contains(&x) && (top..top + h).contains(&y)
}

pub(super) fn crop(image: &Picture, [left, top, w, h]: Rect) -> Picture {
    let mut pixels = Vec::with_capacity((w * h * 3) as usize);
    for y in top..top + h {
        let start = (y as usize * image.width + left as usize) * 3;
        pixels.extend_from_slice(&image.pixels[start..start + w as usize * 3]);
    }
    Picture { width: w as usize, height: h as usize, pixels }
}

#[derive(Default)]
struct Gradient {
    image: u64,
    reference: u64,
    channels: u64,
}

fn mean(sum: u64, count: u64) -> Option<f64> {
    (count > 0).then(|| sum as f64 / count as f64)
}

pub(super) fn measure(
    view: &View,
    image: &Picture,
    reference: Option<&Picture>,
    baseline: Option<&Picture>,
    transition: Option<&Picture>,
    previous: &mut Vec<i16>,
) -> Result<Value> {
    let [left, top, width, height] = view.crop;
    let masked = |x, y| view.mask.iter().any(|area| inside(*area, x, y));
    let rgb = |x: u32, y: u32| (y as usize * image.width + x as usize) * 3;
    let mut hist = [0u64; 256];
    let (mut count, mut difference, mut error, mut crawl) = (0u64, 0u64, 0u64, 0u64);
    let mut jump = 0u64;
    let mut gradient = Gradient::default();
    let mut residual = Vec::new();
    for y in top..top + height {
        for x in left..left + width {
            if masked(x, y) {
                continue;
            }
            let i = rgb(x, y);
            count += 1;
            let byte = |channel: usize| usize::from(image.pixels[i + channel]);
            let luma = (54 * byte(0) + 183 * byte(1) + 19 * byte(2) + 128) / 256;
            hist[luma] += 1;
            for c in i..i + 3 {
                let value = image.pixels[c];
                if let Some(old) = baseline {
                    difference += u64::from(value.abs_diff(old.pixels[c]));
                }
                if let Some(old) = transition {
                    jump += u64::from(value.abs_diff(old.pixels[c]));
                }
                if let Some(fine) = reference {
                    let signed = i16::from(value) - i16::from(fine.pixels[c]);
                    if let Some(before) = previous.get(residual.len()) {
                        crawl += u64::from(signed.abs_diff(*before));
                    }
                    residual.push(signed);
                    error += u64::from(signed.unsigned_abs());
                }
                for (dx, dy) in [(1, 0), (0, 1)] {
                    if x + dx >= left + width || y + dy >= top + height || masked(x + dx, y + dy) {
                        continue;
                    }
                    let next = rgb(x + dx, y + dy) + c - i;
                    gradient.image += u64::from(value.abs_diff(image.pixels[next]));
                    if let Some(fine) = reference {
                        gradient.reference += u64::from(fine.pixels[c].abs_diff(fine.pixels[next]));
                    }
                    gradient.channels += 1;
                }
            }
        }
    }
    if count == 0 {
        return Err(
            Problem::usage(format!("the mask hides all of `{}`", view.name)).fix("keep part of the crop visible")
        );
    }
    let percentile = |p: u64| {
        let target = (count * p).div_ceil(100u64);
        let mut seen = 0;
        hist.iter()
            .position(|n| {
                seen += *n;
                seen >= target
            })
            .unwrap_or(255)
    };
    let (low, high) = (percentile(5), percentile(95));
    let mut report = json!({"pixels":count,"luma_p05":low,"luma_p95":high,
        "contrast":high-low,"gradient":mean(gradient.image,gradient.channels)});
    if baseline.is_some() {
        report["difference"] = json!(mean(difference, count * 3));
    }
    if transition.is_some() {
        report["jump"] = json!(mean(jump, count * 3));
    }
    if reference.is_some() {
        report["error"] = json!(mean(error, count * 3));
        report["reference_gradient"] = json!(mean(gradient.reference, gradient.channels));
        report["gradient_ratio"] = json!(mean(gradient.image, gradient.reference));
        if view.pan.is_some() && previous.len() == residual.len() {
            report["crawl"] = json!(mean(crawl, count * 3));
        }
    }
    *previous = residual;
    Ok(report)
}
