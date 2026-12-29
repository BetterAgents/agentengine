//! The same lip curves drive the card and the cut. In fractions of the marked width.
use crate::head::{Head, Part};
use agentengine_assets::Model;
use agentengine_core::{Fault, Result, Vec2, Vec3};

pub const BANDS: [[u8; 3]; 5] = [[64, 27, 32], [211, 92, 106], [57, 21, 37], [255, 240, 217], [64, 27, 32]];
pub const NAMES: [&str; 20] = [
    "sil",
    "PP",
    "FF",
    "TH",
    "DD",
    "kk",
    "CH",
    "SS",
    "nn",
    "RR",
    "aa",
    "E",
    "ih",
    "oh",
    "ou",
    "jawOpen",
    "mouthSmileLeft",
    "mouthSmileRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
];

#[derive(Clone, Copy)]
pub struct Eye {
    pub mesh: usize,
    pub surface: usize,
    pub at: Vec3,
    pub radius: f32,
}

pub struct Mouth<'a> {
    pub part: &'a Part,
    pub at: Vec3,
    pub width: f32,
    pub painted: bool,
    pub eyes: Option<[Eye; 2]>,
}

impl<'a> Mouth<'a> {
    pub fn new(model: &Model, head: &'a Head, mark: Vec2, width: f32, eyes: Option<[Vec2; 2]>) -> Result<Self> {
        let (part, centre) = head.mark(mark, "mouth")?;
        for side in [-0.5, 0.5] {
            let edge = mark + Vec2::new(side * width, 0.);
            if edge.x == mark.x {
                return Err(Fault::new("the two corners of the mouth coincide").fix("increase --width in grid squares"));
            }
            if part.hit(edge).is_none_or(|v| (v.p.z - centre.p.z).abs() > width * 1.15) {
                return Err(Fault::new("a mouth corner leaves the face")
                    .fix("make --width smaller or move --mouth on the grid"));
            }
        }
        let eyes = if let Some([a, b]) = eyes {
            if a.x >= b.x || a.y.min(b.y) <= mark.y {
                return Err(Fault::new("the eye marks must be above the mouth, in order from left to right")
                    .fix("read --eyes X,Y X,Y from --look"));
            }
            let hits = [head.mark(a, "first eye")?, head.mark(b, "second eye")?];
            let radius = (hits[0].1.p - hits[1].1.p).length() as f32 * 0.27;
            if radius <= f32::EPSILON || !radius.is_finite() {
                return Err(Fault::new("the eyes coincide").fix("mark the two eyes farther apart on --look"));
            }
            Some(hits.map(|(p, v)| Eye { mesh: p.mesh, surface: p.surface, at: v.p, radius }))
        } else {
            None
        };
        let painted = part.material.and_then(|i| model.materials.get(i)).is_some_and(|m| m.image.is_some());
        Ok(Self { part, at: centre.p, width, eyes, painted })
    }
}

/// One section from bottom to top. The outer two bands draw a narrow crease,
/// the other three (tongue, dark inside, teeth) have zero area at rest.
pub fn lips(name: &str, along: f32) -> [f32; 6] {
    // Span, opening, rise at the corners, upper teeth and tongue.
    let (span, gap, smile, teeth, tongue) = match name {
        "sil" => (0.76, 0.01, 0.018, 0., 0.),
        "PP" => (0.68, 0.012, -0.035, 0., 0.),
        "FF" => (0.79, 0.11, 0.020, 0.78, 0.),
        "TH" => (0.76, 0.16, 0.010, 0.35, 0.64),
        "DD" => (0.85, 0.19, 0.041, 0.36, 0.29),
        "kk" => (0.73, 0.25, 0.008, 0.19, 0.11),
        "CH" => (0.56, 0.15, -0.022, 0.46, 0.),
        "SS" => (0.92, 0.075, 0.038, 0.81, 0.),
        "nn" => (0.78, 0.08, 0.022, 0.35, 0.44),
        "RR" => (0.55, 0.21, 0.016, 0.12, 0.27),
        "aa" => (0.88, 0.37, 0.015, 0.13, 0.29),
        "jawOpen" => (0.82, 0.33, 0., 0.17, 0.23),
        "E" => (1.0, 0.22, 0.123, 0.45, 0.15),
        "ih" => (0.91, 0.14, 0.078, 0.42, 0.07),
        "oh" => (0.53, 0.38, 0., 0., 0.18),
        "ou" => (0.35, 0.24, 0., 0., 0.),
        _ => (0.8, 0., 0.045, 0., 0.),
    };
    let x = (2. * along / span).clamp(-1., 1.);
    let round = (1. - x * x).max(0.).sqrt();
    let h = round * gap;
    let rim = round * 0.021;
    let mid = smile * x * x - h * 0.16;
    let bottom = mid - h * 0.5;
    let top = mid + h * 0.5;
    [bottom - rim, bottom, bottom + h * tongue * round, top - h * teeth * round, top, top + rim]
}
