//! A second mesh, small enough that only the features need morph targets.
use super::body::{self, Part};
use agentengine_animation::face::SHAPES;
use agentengine_core::Vec3;

pub const MATERIALS: [(&str, [f32; 3], f32, [f32; 3]); 4] = [
    ("ink", [0.012, 0.015, 0.025], 0.6, [0.; 3]),
    ("lip", [0.095, 0.04, 0.038], 0.46, [0.; 3]),
    ("ivory", [0.9, 0.89, 0.78], 0.43, [0.; 3]),
    ("tongue", [0.68, 0.13, 0.11], 0.55, [0.; 3]),
];

pub fn controls() -> impl Iterator<Item = &'static str> {
    SHAPES.into_iter().chain([
        "jawOpen",
        "mouthSmileLeft",
        "mouthSmileRight",
        "mouthFrownLeft",
        "mouthFrownRight",
        "browDownLeft",
        "browDownRight",
        "browOuterUpLeft",
        "browOuterUpRight",
        "eyeBlinkLeft",
        "eyeBlinkRight",
        "eyeLookInLeft",
        "eyeLookInRight",
        "eyeLookOutLeft",
        "eyeLookOutRight",
        "eyeLookUpLeft",
        "eyeLookUpRight",
        "eyeLookDownLeft",
        "eyeLookDownRight",
    ])
}

/// Dimensions in mm. Half width, opening above and below the seam, rise at the corners,
/// thickness of the lip, visible teeth, visible tongue, how far the lips come forward.
fn lips(name: &str) -> [f32; 8] {
    match name {
        "sil" => [20., 0.55, 0.6, -0.3, 1.5, 0., 0., 0.],
        "PP" => [14., 0.2, 0.2, 1.2, 3.8, 0., 0., 3.5],
        "FF" => [23., 6.5, 1., -2.5, 2.3, 5.5, 0., 1.],
        "TH" => [22., 4., 8., 2., 2.2, 3.6, 6.3, 1.5],
        "DD" => [18., 7.5, 5., -2., 2.2, 4.7, 4.8, 0.],
        "kk" => [20., 4., 12., -1., 2.1, 3., 4., 0.],
        "CH" => [14., 6., 4., 0., 3.6, 6., 1., 3.7],
        "SS" => [26., 2., 2.8, 2.5, 1.8, 4., 0., 0.],
        "nn" => [15., 2., 4., 1., 2., 2.8, 1.9, 0.],
        "RR" => [11.5, 4.8, 9., -1., 3.8, 1.1, 3.7, 3.5],
        "aa" | "jawOpen" => [20., 10., 20., 2., 2.75, 4.8, 9., 1.],
        "E" => [28., 7., 12., 6., 2.4, 5.7, 3., 0.],
        "ih" => [27., 4.5, 6.5, 9., 2.2, 3., 0., 0.],
        "oh" => [14., 10., 16., 0., 3.7, 1., 3., 3.4],
        "ou" => [8., 7., 9., 0., 4., 0., 0., 6.],
        "mouthSmile" => [27., 2., 6., 12., 2.3, 5., 0., 0.],
        "mouthFrown" => [22., 1.5, 1.5, -8., 2., 0., 0., 0.],
        _ => [19., 1., 1.7, 6.5, 1.8, 0.25, 0.2, 0.],
    }
}

/// Trace back to the front of the shell. The visor lies 3 mm above it.
fn point(x: f32, y: f32, height: f32) -> Vec3 {
    let (mut front, mut back) = (-0.12, -0.025);
    let mut p = Vec3::new(x * 0.001, y * 0.001, 0.);
    for _ in 0..16 {
        p.z = (front + back) * 0.5;
        if body::skull(p) > 0. {
            front = p.z;
        } else {
            back = p.z;
        }
    }
    p.z = front - height * 0.001;
    p
}

/// Two edges from left to right. Vertices keep their places in the list even where the edges meet.
fn strip(part: &mut Part, edges: impl Fn(f32, f32) -> [Vec3; 2]) {
    for i in 0..=24 {
        let u = (i - 12) as f32 / 12.;
        let at = part.points.len() as u32;
        for p in edges(u, (1. - u * u).sqrt()) {
            part.points.push(p);
            part.normals.push(Vec3::new(p.x / 0.07, (p.y - 1.67) / 0.09, -1.).normalized());
            part.weights.push([(body::bone("head"), 1.), (0, 0.), (0, 0.), (0, 0.)]);
        }
        if i > 0 {
            let end = part.points.len();
            if part.points[end - 4] != part.points[end - 3] {
                part.corners.extend([at - 2, at - 1, at]);
            }
            if part.points[end - 2] != part.points[end - 1] {
                part.corners.extend([at, at - 1, at + 1]);
            }
        }
    }
}

pub fn parts(control: &str) -> [Part; 4] {
    let mut parts = std::array::from_fn(|i| Part::empty(body::MATERIALS.len() + i));
    let [ink, _, ivory, _] = &mut parts;
    for (side, name) in [(-1., "Left"), (1., "Right")] {
        let active = control.strip_suffix(name).unwrap_or("");
        let blink = active == "eyeBlink";
        let x = side
            * match active {
                "eyeLookIn" => 22.,
                "eyeLookOut" => 34.,
                _ => 28.,
            };
        let y = match active {
            "eyeLookUp" => 1696.,
            "eyeLookDown" => 1688.,
            _ => 1692.,
        };
        let eye = |u: f32, q: f32| {
            let y = if blink { y - 2. * q } else { y };
            let height = if blink { 1.1 } else { 10.5 };
            [-1., 1.].map(|s| point(x + 7.2 * u, y + s * height * q, 4.6))
        };
        strip(ink, eye);
        strip(ivory, |u, q| {
            let r = if blink { 0. } else { 2. };
            [-1., 1.].map(|s| point(x + 2. + r * u, y + 2. * r + s * r * q, 5.2))
        });
        strip(ink, |u, q| {
            let lift = match active {
                "browDown" => 5. * side * u - 4.,
                "browOuterUp" => 4. + 2. * side * u,
                _ => 0.,
            };
            [1.3, 4.7].map(|h| point(side * 28. + 12. * u, 1711. + lift + q * h, 4.5))
        });
    }

    let half =
        control.strip_suffix("Left").map(|c| (c, -1.)).or_else(|| control.strip_suffix("Right").map(|c| (c, 1.)));
    let mouth = |u: f32, q: f32| {
        let [width, up, down, rise, rim, teeth, tongue, push] = match half {
            Some((name, side)) => {
                let (rest, target) = (lips(""), lips(name));
                let share = (0.5 + side * u).clamp(0., 1.);
                std::array::from_fn(|i| rest[i] + (target[i] - rest[i]) * share)
            }
            None => lips(control),
        };
        let mid = 1635. + rise * u * u;
        let (bottom, top) = (mid - down * q, mid + up * q);
        let edge = |y| point((width + rim) * u, y, 1.4 + push * 0.6);
        let inside = |y| point(width * u, y, 2.5 + push * (0.5 + 0.5 * q));
        [
            edge(bottom - rim * q),
            inside(bottom),
            inside(bottom + tongue * q * q),
            inside(top - teeth * q * q),
            inside(top),
            edge(top + rim * q),
        ]
    };
    // The bands meet at the same vertices in every pose, including a half-open mouth.
    for (i, material) in [1, 3, 0, 2, 1].into_iter().enumerate() {
        let part = &mut parts[material];
        strip(part, |u, q| {
            let row = mouth(u, q);
            [row[i], row[i + 1]]
        });
    }
    parts
}
