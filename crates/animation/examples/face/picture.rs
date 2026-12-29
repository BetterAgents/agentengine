//! Orthographic previews made from the vertices the engine reads back from the file.
use crate::head::{self, CENTRE, Part, SIZE, interpolate, paint, weights};
use agentengine_animation::Rig;
use agentengine_assets::Gltf;
use agentengine_core::{Basis, Result, Transform3D, Vec2, Vec3};
use image::{Rgb, RgbImage, imageops};

const BACK: Rgb<u8> = Rgb([35, 45, 62]);
const INK: Rgb<u8> = Rgb([223, 239, 248]);
const MARK: Rgb<u8> = Rgb([101, 223, 211]);

fn portrait(source: &Gltf, parts: &[Part], side: u32) -> RgbImage {
    let mut image = RgbImage::from_pixel(side, side, BACK);
    let mut depth = vec![f32::NEG_INFINITY; (side * side) as usize];
    let scale = side as f32 / SIZE;
    for part in parts {
        for t in &part.triangles {
            let tri = t.map(|i| part.vertices[i as usize]);
            if !part.visible(tri) {
                continue;
            }
            let points = tri.map(|v| Vec3::new(v.p.x * scale, (SIZE - v.p.y) * scale, v.p.z));
            let [a, b, c] = points;
            let low = a.min(b).min(c).floor();
            let high = a.max(b).max(c).ceil();
            for y in low.y as u32..(high.y as u32).min(side) {
                for x in low.x as u32..(high.x as u32).min(side) {
                    let Some(w) = weights(points, Vec2::new(x as f32 + 0.5, y as f32 + 0.5)) else { continue };
                    let v = interpolate(tri, w);
                    let at = (y * side + x) as usize;
                    if v.p.z <= depth[at] {
                        continue;
                    }
                    depth[at] = v.p.z;
                    let light = 0.67 + 0.36 * v.n.dot(Vec3::new(-0.46, 0.49, 0.74)).max(0.);
                    let rgb = paint(source, part, v) * (255. * light);
                    image.put_pixel(x, y, Rgb(rgb.to_array().map(|c| c.round() as u8)));
                }
            }
        }
    }
    image
}

pub fn grid(source: &Gltf, parts: &[Part]) -> RgbImage {
    const STEP: u32 = 36;
    const END: u32 = SIZE as u32 * STEP;
    const GAP: u32 = 34;
    let mut picture = RgbImage::from_pixel(END + 2 * GAP + 1, END + 2 * GAP + 1, BACK);
    imageops::replace(&mut picture, &portrait(source, parts, END), GAP.into(), GAP.into());
    for i in 0..=SIZE as u32 {
        let major = i % 4 == 0;
        let ink = if major { MARK } else { INK };
        let x = GAP + i * STEP;
        let y = GAP + END - i * STEP;
        for edge in [GAP / 2, END + GAP + GAP / 2] {
            label(&mut picture, x, edge, &i.to_string(), ink);
            label(&mut picture, edge, y, &i.to_string(), ink);
        }
        for j in GAP..=GAP + END {
            for (a, b) in [(x, j), (j, y)] {
                let pixel = picture.get_pixel_mut(a, b);
                for c in 0..3 {
                    let alpha = if major { 0.4 } else { 0.18 };
                    pixel[c] = (f32::from(pixel[c]) * (1. - alpha) + f32::from(ink[c]) * alpha) as u8;
                }
            }
        }
    }
    picture
}

// The same little letters everywhere, even without a system font. Each byte is a column, top bit first.
fn label(image: &mut RgbImage, x: u32, y: u32, word: &str, ink: Rgb<u8>) {
    let left = x.saturating_sub(word.len() as u32 * 6 - 1);
    for (i, letter) in word.to_ascii_uppercase().bytes().enumerate() {
        let columns: [u8; 5] = match letter {
            b'0' => [62, 65, 65, 65, 62],
            b'1' => [0, 33, 127, 1, 0],
            b'2' => [33, 67, 69, 73, 49],
            b'3' => [34, 65, 73, 73, 54],
            b'4' => [12, 20, 36, 127, 4],
            b'5' => [114, 81, 81, 81, 78],
            b'6' => [62, 73, 73, 73, 6],
            b'7' => [64, 71, 72, 80, 96],
            b'8' => [54, 73, 73, 73, 54],
            b'9' => [48, 73, 73, 73, 62],
            b'A' => [63, 72, 72, 72, 63],
            b'B' => [127, 73, 73, 73, 54],
            b'C' => [62, 65, 65, 65, 34],
            b'D' => [127, 65, 65, 65, 62],
            b'E' => [127, 73, 73, 73, 65],
            b'F' => [127, 72, 72, 72, 64],
            b'G' => [62, 65, 73, 73, 46],
            b'H' => [127, 8, 8, 8, 127],
            b'I' => [0, 65, 127, 65, 0],
            b'J' => [2, 1, 1, 1, 126],
            b'K' => [127, 8, 20, 34, 65],
            b'L' => [127, 1, 1, 1, 1],
            b'M' => [127, 32, 16, 32, 127],
            b'N' => [127, 32, 16, 8, 127],
            b'O' => [62, 65, 65, 65, 62],
            b'P' => [127, 72, 72, 72, 48],
            b'Q' => [62, 65, 69, 66, 61],
            b'R' => [127, 72, 76, 74, 49],
            b'S' => [49, 73, 73, 73, 70],
            b'T' => [64, 64, 127, 64, 64],
            b'U' => [126, 1, 1, 1, 126],
            b'V' => [124, 2, 1, 2, 124],
            b'W' => [126, 1, 6, 1, 126],
            b'X' => [99, 20, 8, 20, 99],
            b'Y' => [96, 16, 15, 16, 96],
            b'Z' => [67, 69, 73, 81, 97],
            _ => [0; 5],
        };
        for (k, column) in columns.into_iter().enumerate() {
            for j in 0..7 {
                if column & (64 >> j) != 0 {
                    for n in 0..4 {
                        image.put_pixel(left + i as u32 * 12 + k as u32 * 2 + n % 2, y - 7 + j * 2 + n / 2, ink);
                    }
                }
            }
        }
    }
}

pub type Mood = (&'static str, Vec<(&'static str, f32)>);

pub fn sheet(source: &Gltf, grid: Transform3D, names: &[&str], moods: &[Mood]) -> Result<(RgbImage, RgbImage)> {
    let rig = Rig::of(&source.model);
    let tile = |controls: &[(&str, f32)], degrees: f64, side: u32| -> Result<RgbImage> {
        let turn = Basis::from_axis_angle(Vec3::UP, degrees.to_radians());
        let camera = Transform3D::new(turn, CENTRE - turn * CENTRE) * grid;
        let mut parts = head::parts(&source.model, &rig, controls)?;
        for p in &mut parts {
            p.transform(camera);
        }
        let large = portrait(source, &parts, side * 2);
        Ok(imageops::resize(&large, side, side, imageops::FilterType::Triangle))
    };
    let mut sheet = RgbImage::from_pixel(5 * 244, (names.len() as u32 / 5 + 2) * 276, Rgb([16, 24, 36]));
    let mut draw = |i: usize, name: &str, controls: &[(&str, f32)], angle: f64| -> Result<()> {
        let x = i as u32 % 5 * 244;
        let y = i as u32 / 5 * 276;
        let image = tile(controls, angle, 240)?;
        imageops::replace(&mut sheet, &image, (x + 2).into(), (y + 2).into());
        label(&mut sheet, x + 122, y + 258, name, if i >= names.len() { MARK } else { INK });
        Ok(())
    };
    for (i, name) in names.iter().enumerate() {
        draw(i, name, &[(name, 1.)], 0.)?;
    }
    let end = names.len();
    draw(end, "rest", &[], 0.)?;
    for (i, (name, controls)) in moods.iter().enumerate() {
        draw(end + 1 + i, name, controls, 0.)?;
    }
    let half = [("E", 0.5), ("ou", 0.5)];
    draw(end + 3, "E to ou", &half, 0.)?;
    draw(end + 4, "half aa", &[("aa", 0.5)], 0.)?;
    draw(end + 5, "rest", &[], -38.)?;
    draw(end + 6, "aa", &[("aa", 1.)], -38.)?;
    draw(end + 7, "E to ou", &half, 38.)?;
    draw(end + 8, "ou", &[("ou", 1.)], 38.)?;
    draw(end + 9, "E", &[("E", 1.)], 38.)?;

    // A short line, one picture per sound: "Move over."
    let line = ["sil", "PP", "ou", "FF", "oh", "FF", "E", "RR", "sil"];
    let width = 196 * line.len() as u32;
    let mut strip = RgbImage::from_pixel(width, 268, Rgb([16, 24, 36]));
    label(&mut strip, width / 2, 20, "Move over", MARK);
    for (i, name) in line.iter().enumerate() {
        let image = tile(&[(name, 1.)], 0., 192)?;
        let x = i as u32 * 196;
        imageops::replace(&mut strip, &image, (x + 2).into(), 40);
        label(&mut strip, x + 98, 250, name, INK);
    }
    Ok((sheet, strip))
}
