//! Broadleaf trees and shrubs. Grow once, then keep progressively fewer sides of the same
//! branches and fewer sprays on each twig. All levels share the same root and wind weights.
use super::*;
use crate::noise::hash;

const UP: Vec3 = Vec3::UP;

fn radial(turns: f64) -> Vec3 {
    let (x, z) = sin_cos(turns);
    Vec3::new(x, 0., z)
}

impl Plant {
    /// A tree or bush with bark and two-sided leaf clusters. Other plants keep their usual form.
    pub fn natural_form(self, seed: u32, nth: u32, palette: Palette) -> Form {
        if !matches!(self, Self::Tree | Self::Bush) {
            return form(self, nth, palette);
        }
        let bush = self == Self::Bush;
        let seed = hash(seed, (nth % FORMS) as i32, self as i32);
        let mut make = Maker::new(palette, seed, self.height());
        let pixels = if bush { [235., 85., 27.] } else { [108., 39., 12.] };
        make.form.errors = vec![0., 0.7 / pixels[0], 0.7 / pixels[1], 0.7 / pixels[2]];
        make.form.levels.push(Vec::new());
        make.grow(bush);
        make.form
    }
}

impl Maker {
    fn grow(&mut self, bush: bool) {
        let turn = self.chance(0);
        let wide = self.between(1, 0.83, 1.21);
        let rise = self.between(2, 0.92, 1.08);
        let lean = radial(turn) * self.between(3, 0.13, 0.65);
        let first = self.between(4, 1.57, 2.37);
        let count = if bush { 8 } else { 13 };
        let mut trunk = Vec::new();
        if bush {
            self.crown = (UP * 0.51, 0.55);
        } else {
            self.crown = (UP * (4. * rise) + lean * 0.7, 2.0);
            let girth = self.between(5, 0.17, 0.225);
            let kink = radial(turn + 0.22) * girth;
            trunk.extend([
                (UP * -0.61, girth * 1.85),
                (UP * 0.02, girth * 1.68),
                (UP * 0.27 - kink * 0.05, girth * 1.23),
                (UP * 0.72 + kink * 0.11, girth * 1.08),
                (UP * 1.2 + kink * 0.32, girth),
            ]);
            for i in 0..=count {
                let t = f64::from(i) / f64::from(count);
                let y = mix(first, 5.04 * rise, t);
                let bend = lean * (0.14 + 0.86 * t) + kink * (0.19 + 0.57 * real::sin(7. * t));
                let point = UP * y + bend + radial(self.chance(10 + i)) * (0.027 + 0.043 * t);
                trunk.push((point, girth * (0.94 - 0.84 * t)));
            }
            self.stem(&trunk, [20, 10, 6, 4]);
            // Buttresses broaden where they leave the trunk, then turn into the soil.
            for i in 0..7 {
                let out = radial(turn + (f64::from(i) + self.chance(30 + i) * 0.5) / 7.);
                let root = out * girth;
                let tip = root * self.between(40 + i, 2.75, 4.35);
                let bend = UP.cross(root) * self.between(50 + i, -0.55, 0.55);
                self.stem(
                    &[
                        (root * 0.45 + UP * self.between(60 + i, 0.44, 0.71), girth * 0.44),
                        (root * 0.92 + UP * 0.28, girth * 0.5),
                        (root * 1.36 + UP * 0.13 + bend * 0.18, girth * 0.54),
                        (root * 1.77 + UP * 0.026 + bend * 0.64, girth * 0.41),
                        (tip * 0.84 + bend - UP * 0.065, girth * 0.27),
                        (tip + bend * 1.4 - UP * 0.59, girth * 0.11),
                    ],
                    [8, 5, 3, 0],
                );
            }
        }
        for i in 0..count {
            let t = f64::from(i) / f64::from(count - 1);
            let out = radial(turn + f64::from(i) * 0.381_966 + self.between(70 + i, -0.065, 0.065));
            let side = UP.cross(out);
            let (base, radius, reach, up) = if bush {
                (out * 0.08 - UP * 0.09, 0.035, 0.66 - 0.51 * t, 0.45 + 0.39 * t)
            } else {
                let (at, girth) = trunk[i as usize + 5];
                let length = 1.46 + 0.24 * real::sin(t * 5.2) - 0.78 * t * t;
                (at, girth * self.between(90 + i, 0.42, 0.69), length, 0.94 - 0.42 * t)
            };
            let reach = reach * wide * self.between(110 + i, 0.72, 1.16);
            let lift = up * self.between(130 + i, 0.66, 1.46);
            let bow = side * (reach * self.between(150 + i, -0.38, 0.38));
            let sweep = self.between(270 + i, -0.51, 0.48);
            let fork: Vec<_> = (0..=5)
                .map(|j| {
                    let s = f64::from(j) / 5.;
                    let elbow = side * (reach * s * self.between(170 + i * 6 + j, -0.07, 0.07));
                    let at =
                        base + out * (reach * s) + UP * (lift * s * (1. + sweep * (1. - s))) + bow * (s * s) + elbow;
                    let collar = if j == 0 { 1.4 } else { 1. };
                    (at, radius * (1. - 0.89 * s) * collar)
                })
                .collect();
            self.stem(&fork, if bush { [5, 3, 3, 3] } else { [8, 5, 3, 3] });
            // At the ends of the boughs the twigs split and fan out in alternating directions.
            for j in (if bush { 3 } else { 2 })..=5 {
                let seed = 300 + (i * 4 + j - 2) * 10;
                let from = fork[j as usize].0;
                let sign = if (i + j) % 2 == 0 { 1. } else { -1. };
                let dir =
                    (out * self.between(seed, 0.18, 1.15) + side * sign + UP * self.between(seed + 1, -0.44, 1.35))
                        .normalized();
                let span = self.between(seed + 2, 0.24, 0.58) * if bush { 0.39 } else { 1. };
                let tip = from + dir * span + UP * (0.24 * span);
                let middle = from.lerp(tip, 0.52) - (out * sign + UP) * (0.08 * span);
                let r = span * 0.039;
                self.stem(&[(from, r), (middle, r * 0.71), (tip, r * 0.22)], [4, 3, 0, 0]);
                self.sprays(middle, tip, if bush { 0.33 } else { 0.67 }, hash(self.seed, i as i32, j as i32));
            }
        }
    }

    // The same weight at a branch junction, on both the limb and its shoots.
    fn flex(&self, at: Vec3) -> f32 {
        let rise = (at.y / self.tall - 0.09).clamp(0., 1.);
        let width = (at.x * at.x + at.z * at.z).sqrt();
        (rise * (0.38 * rise + 0.13 * width)).min(1.)
    }

    fn stem(&mut self, line: &[(Vec3, f64)], sides: [u32; 4]) {
        let first = self.form.points.len() as u32;
        let full = sides[0];
        let stride = full + 1;
        let tint = self.palette.bark;
        let phase = self.chance(first);
        // A narrow twig takes only part of the pattern. Otherwise a fine groove on a trunk
        // would collapse into a hairline on each smaller branch.
        let wrap = (line[0].1 * 4.).clamp(0.09, 1.);
        let mut side = (line[1].0 - line[0].0).get_any_perpendicular();
        let mut along = phase;
        for (i, &(at, radius)) in line.iter().enumerate() {
            let (before, r0) = line[i.saturating_sub(1)];
            let (after, r1) = line[(i + 1).min(line.len() - 1)];
            let axis = (after - before).normalized();
            // Parallel transport keeps the grain running around an elbow without twisting a ring.
            side = (side - axis * side.dot(axis)).normalized();
            let across = side.cross(axis);
            let slope = (r0 - r1) / (after - before).length();
            along += (at - before).length() / 1.76;
            for k in 0..=full {
                let u = f64::from(k) / f64::from(full);
                let angle = f64::from(k % full) / f64::from(full);
                let (s, c) = sin_cos(angle + 0.047 * along);
                let out = side * f64::from(c) + across * f64::from(s);
                let (flute, c) = sin_cos(angle * 7. + 0.13 * along);
                let rough =
                    0.085 * f64::from(flute) + 0.14 * (unit(self.seed, first as i32, (k % full) as i32, 9) - 0.5);
                let point = at + out * (radius * (1. + rough));
                let ridge = if full >= 12 { -0.18 * f64::from(c) } else { 0. };
                let normal = (out + axis * slope + out.cross(axis) * ridge).normalized();
                let ground = 0.39 * (1. - step(-0.12, 0.73, point.y()));
                let shade = 0.12 * step(0.8, 3.2, point.y());
                let color = tint.darkened(0.1 + ground + shade - rough * 0.53);
                self.corner(point, normal, color, self.flex(at));
                self.form.uv.push(Vec2::new((u * wrap + phase) as f32, along as f32));
                self.form.leaves.push(Vec2::new(-1., 0.));
            }
        }
        for (level, sides) in sides.into_iter().enumerate() {
            let list = &mut self.form.levels[level];
            let rings = line.len() as u32 - 1;
            let skip = if level == 3 {
                5
            } else if level == 2 {
                2
            } else {
                1
            };
            for n in (0..rings).step_by(skip) {
                let down = stride * (rings - n).min(skip as u32);
                for k in 0..sides {
                    let edge = |k| first + n * stride + (k * full + sides / 2) / sides;
                    let (a, b) = (edge(k), edge(k + 1));
                    list.extend([a, a + down, b, b, a + down, b + down]);
                }
            }
        }
    }

    fn sprays(&mut self, start: Vec3, tip: Vec3, length: f64, seed: u32) {
        let (center, radius) = self.crown;
        let outside = (tip - center).normalized();
        let axis = (tip - start).normalized();
        // Lead with three spreading shoots, then fill the spaces between.
        for i in 0..8 {
            let pick = |n| unit(seed, i, 0, n);
            let root = tip.lerp(start, if i == 0 { 0. } else { pick(1) });
            let turn = unit(seed, 0, 0, 1) + f64::from(i) * 0.382 + 0.17 * pick(10);
            let along = (radial(turn) + axis * 0.72 + UP * (pick(2) * 2.22 - 1.15)).normalized();
            let side = UP.cross(along).normalized().rotated(along, mix(-1.26, 1.26, pick(3)));
            let face = along.cross(side);
            let size = length * mix(0.75, 1.14, pick(4)) * if i < 3 { 1.16 } else { 1. };
            let width = size * mix(0.67, 1.19, pick(5));
            let curl = size * mix(-0.39, 0.19, pick(6));
            let tile = Vec2::new((pick(7) * 2.).floor() as f32, (pick(8) * 2.).floor() as f32);
            let twist = mix(-0.91, 0.91, pick(11));
            let fold = size * mix(0.063, 0.18, pick(12));
            let first = self.form.points.len() as u32;
            // Twist the shoot around its midrib and lift its centre. Only the closest level
            // needs the fold. The next one still follows the curved outline on both sides.
            for (t, sign) in [(0., -1.), (0., 1.), (0.5, -1.), (0.5, 1.), (1., -1.), (1., 1.), (0.5, 0.)] {
                let across = side.rotated(along, twist * (t - 0.5));
                let spine = root + along * (t * size) + face * (curl * t * t);
                let wing = across * (sign * width * (0.5 - 0.14 * t * t));
                let point = spine + wing + face * if sign == 0. { fold } else { 0. };
                let out = (point - center) / f64::from(radius);
                let exposed = (0.36 * out.length() + 0.4 * out.y() + 0.26 * t + 0.13).clamp(0., 1.);
                let light = 0.54 * exposed + 0.35 * pick(9) + 0.15 * t;
                let color = self.leaf(light).darkened((1. - exposed) * 0.23);
                let normal = (outside * 0.56
                    + UP * 0.58
                    + along * (0.34 + t * 0.51)
                    + along.cross(across) * 0.61
                    + across * (sign * 0.66))
                    .normalized();
                self.corner(point, normal, color, self.flex(spine));
                self.form.uv.push((tile + Vec2::new((sign * 0.5 + 0.5) as f32, t as f32)) * 0.5);
                self.form.leaves.push(Vec2::new(exposed as f32, t as f32));
            }
            for pair in [0, 1, 3, 5, 4, 2, 0].windows(2) {
                self.form.levels[0].extend([first + pair[0], first + pair[1], first + 6]);
            }
            let quad = |a, b| [a, a + 1, b, b, a + 1, b + 1];
            self.form.levels[1].extend(quad(first, first + 2));
            self.form.levels[1].extend(quad(first + 2, first + 4));
            // Flatten the curl before shedding any shoots. Dropping both at
            // once opens holes in the middle of a crown as the eye retreats.
            self.form.levels[2].extend(quad(first, first + 4));
            if i < 6 {
                self.form.levels[3].extend(quad(first, first + 4));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_wood_and_outer_sprays_survive_every_level() {
        for plant in [Plant::Tree, Plant::Bush] {
            let palette = plant.palette();
            for nth in 0..FORMS {
                let make = |seed| plant.natural_form(seed, nth, palette);
                let made = make(u32::MAX);
                assert_eq!(made, make(u32::MAX));
                assert_ne!(made.points, make(0).points);
                assert_eq!(made.levels.len(), 4);
                assert!(made.levels.windows(2).all(|pair| pair[0].len() > pair[1].len()));
                assert!(made.points.iter().all(|p| p.is_finite()));
                assert!(made.normals.iter().all(|n| n.is_normalized()));
                assert_eq!(made.points.len(), made.uv.len());
                assert_eq!(made.points.len(), made.leaves.len());
                let below = |i: u32| made.points[i as usize].y < 0. && made.leaves[i as usize].x < 0.;
                let tip = |i: u32| made.leaves[i as usize].y == 1.;
                for level in &made.levels {
                    assert!(level.iter().copied().any(below) && level.iter().copied().any(tip));
                    for &i in level.iter().filter(|&&i| below(i)) {
                        assert_eq!(made.colors[i as usize].a, 0.);
                    }
                }
                let tips = |level: usize| {
                    let mut indices: Vec<_> = made.levels[level].iter().copied().filter(|&i| tip(i)).collect();
                    indices.sort_unstable();
                    indices.dedup();
                    indices
                };
                assert_eq!(tips(1), tips(2));
                let mut fine = made.levels[0].clone();
                fine.sort_unstable();
                assert!(made.levels[3].iter().all(|i| fine.binary_search(i).is_ok()));
            }
        }
    }
}
