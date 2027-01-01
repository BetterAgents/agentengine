//! Exact distances from something round, which is a ball or a capsule, to the simple shapes that are most of every world.
//!
//! Rapier finds all of them by GJK, which goes round by round for any two convex shapes. A capsule is a line with a
//! radius, so a few formulas answer the same sooner, and do not miss beside a face of a kilometre.
use super::dim::*;
use rapier::geometry::{Shape as Form, TypedShape};

/// A ball or a capsule as seen from somewhere.
#[derive(Clone, Copy)]
pub(super) struct Round {
    /// Both ends are in one place for a ball.
    pub line: [Vector; 2],
    pub radius: f32,
}

/// The place of something that is closest to a character, and in which direction that is away from it.
pub(super) struct Near {
    /// Below 0 it is in there.
    pub distance: f32,
    pub point: Vector,
    pub normal: Vector,
}

/// Whether and when something round comes as near as it may.
pub(super) enum Way {
    Free,
    Stops(f32, Near),
}

/// The closest two places of two lines. Of those beside each other that in the middle.
fn between_lines([a, b]: [Vector; 2], [c, d]: [Vector; 2]) -> (Vector, Vector) {
    let (along, other, apart) = (b - a, d - c, a - c);
    let (long, wide) = (along.length_squared(), other.length_squared());
    let (to_a, to_c) = (along.dot(apart), other.dot(apart));
    let part = |over: f32, whole: f32| if whole > 0. { (over / whole).clamp(0., 1.) } else { 0. };
    let slant = along.dot(other);
    let free = long * wide - slant * slant;
    let on_first = if free > 1e-6 * long * wide {
        part(to_c * slant - to_a * wide, free)
    } else if long > 0. {
        // Beside each other. Both ends of the second as parts of the first.
        let (from, to) = (-to_a / long, (slant - to_a) / long);
        let (low, high) = (from.min(to).clamp(0., 1.), from.max(to).clamp(0., 1.));
        (low + high) / 2.
    } else {
        0.
    };
    let on_second = part(other.dot(a + along * on_first - c), wide);
    let on_first = part(along.dot(c + other * on_second - a), long);
    (a + along * on_first, c + other * on_second)
}

/// The closest two places of a line and something convex, of which the nearest place to a point and the edges are known.
/// `None` if they meet.
fn beside(
    line: [Vector; 2],
    onto: impl Fn(Vector) -> Vector,
    edges: impl Iterator<Item = [Vector; 2]>,
    meets: impl FnOnce() -> bool,
) -> Option<(Vector, Vector)> {
    let [a, b] = line;
    let along = b - a;
    let level = 1e-4 * along.length();
    // How far away a place of the line is has no second valley, so an end from which it only gets farther is the nearest.
    let on_a = onto(a);
    let (rises, far) = ((a - on_a).dot(along), (a - on_a).length());
    if rises > level * far {
        return Some((a, on_a));
    }
    let on_b = onto(b);
    let (falls, far_b) = ((b - on_b).dot(along), (b - on_b).length());
    if falls < -level * far_b {
        return Some((b, on_b));
    }
    if rises.abs() <= level * far && falls.abs() <= level * far_b {
        // Beside a wall all of it is as near. The middle is not taken for a step.
        let middle = (a + b) / 2.;
        let on = onto(middle);
        if (middle - on).length() <= far.min(far_b) * 1.00001 {
            return Some((middle, on));
        }
    }
    if rises >= 0. {
        return Some((a, on_a));
    }
    if falls <= 0. {
        return Some((b, on_b));
    }
    if meets() {
        return None;
    }
    let far = |(a, b): &(Vector, Vector)| a.distance_squared(*b);
    edges.map(|edge| between_lines(line, edge)).min_by(|a, b| far(a).total_cmp(&far(b)))
}

/// Whether a line goes through a box around the middle.
fn enters([a, b]: [Vector; 2], half: Vector) -> bool {
    let (mut from, mut to) = (0f32, 1f32);
    let (a, way, half) = (a.to_array(), (b - a).to_array(), half.to_array());
    for ((at, way), half) in a.into_iter().zip(way).zip(half) {
        if way == 0. {
            if at.abs() > half {
                return false;
            }
            continue;
        }
        let (one, other) = ((-half - at) / way, (half - at) / way);
        (from, to) = (from.max(one.min(other)), to.min(one.max(other)));
    }
    from <= to
}

/// Whether [`Round::nearest`] knows this kind of shape, or its parts.
pub(super) fn is_known(form: &dyn Form) -> bool {
    match form.as_typed_shape() {
        TypedShape::Triangle(_) | TypedShape::TriMesh(_) => !FLAT,
        TypedShape::Ball(_)
        | TypedShape::Capsule(_)
        | TypedShape::Cuboid(_)
        | TypedShape::Segment(_)
        | TypedShape::Polyline(_)
        | TypedShape::HeightField(_) => true,
        _ => false,
    }
}

impl Round {
    pub fn new(at: &Pose, form: &dyn Form) -> Option<Self> {
        let (line, radius) = match form.as_typed_shape() {
            TypedShape::Ball(ball) => ([at.translation; 2], ball.radius),
            TypedShape::Capsule(one) => ([*at * one.segment.a, *at * one.segment.b], one.radius),
            _ => return None,
        };
        Some(Self { line, radius })
    }
    pub fn seen_from(&self, at: &Pose) -> Self {
        Self { line: self.line.map(|end| at.inverse_transform_point(end)), ..*self }
    }
    pub fn moved(&self, motion: Vector) -> Self {
        Self { line: self.line.map(|end| end + motion), ..*self }
    }

    /// The nearest place of a simple shape that stands in the middle of all. `None` if Rapier has to be asked, because it
    /// is another shape, or so deep in this one that only the way out counts.
    pub fn nearest(&self, form: &dyn Form) -> Option<Near> {
        let line = self.line;
        let mut skin = 0.;
        let (own, point) = match form.as_typed_shape() {
            TypedShape::Ball(ball) => {
                skin = ball.radius;
                between_lines(line, [Vector::ZERO; 2])
            }
            TypedShape::Capsule(one) => {
                skin = one.radius;
                between_lines(line, [one.segment.a, one.segment.b])
            }
            TypedShape::Segment(one) => between_lines(line, [one.a, one.b]),
            TypedShape::Cuboid(one) => {
                let half = one.half_extents;
                beside(line, |at| at.clamp(-half, half), box_edges(half), || enters(line, half))?
            }
            TypedShape::Triangle(one) => {
                let sides = [[one.a, one.b], [one.b, one.c], [one.c, one.a]];
                let onto = onto_triangle(one)?;
                beside(line, onto, sides.into_iter(), || pierces(line, one))?
            }
            _ => return None,
        };
        let away = own - point;
        let far = away.length();
        if far <= 1e-3 * self.radius.max(1e-6) {
            return None;
        }
        let normal = away / far;
        Some(Near { distance: far - self.radius - skin, point: point + normal * skin, normal })
    }

    /// Go until this shape is as near as `gap`, or for a part `most` of the way. How far apart two convex shapes are has no
    /// second valley along a straight way, so nobody who goes as far as the nearest place allows is too far.
    pub fn go(&self, motion: Vector, form: &dyn Form, gap: f32, most: f32) -> Option<Way> {
        const TURNS: u32 = 20;
        let mut time = 0.;
        let mut turn = 0;
        loop {
            turn += 1;
            let near = self.moved(motion * time).nearest(form)?;
            let into = -motion.dot(near.normal);
            let free = near.distance - gap;
            // No rounding may come between this time and `most`, or what is met first depends on who was asked first.
            let next = time + free / into;
            if into <= 0. || next > most {
                return Some(Way::Free);
            }
            if free <= 0.01 * gap || turn == TURNS {
                return Some(Way::Stops(time, near));
            }
            time = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_world::Random;
    use rapier::parry::query::{DefaultQueryDispatcher, QueryDispatcher, ShapeCastOptions};

    struct Chance(Random);
    impl Chance {
        fn number(&mut self, low: f32, high: f32) -> f32 {
            self.0.range(f64::from(low), f64::from(high)) as f32
        }
        fn vector(&mut self, size: f32) -> Vector {
            Vector::ZERO.to_array().map(|_| self.number(-size, size)).into()
        }
        fn turned(&mut self) -> Rotation {
            let [from, to] = [self.vector(1.), self.vector(1.)].map(|way| way.normalize_or(Vector::X));
            Rotation::from_rotation_arc(from, to)
        }
        /// A round thing, upright half of the time, and something else near it.
        fn pair(&mut self, i: usize) -> (Pose, SharedShape, Pose, SharedShape) {
            let size = [0.1, 1., 30.][i % 3];
            let own = match i % 4 {
                0 => SharedShape::ball(self.number(0.1, 0.5)),
                _ => SharedShape::capsule_y(self.number(0.1, 0.6), self.number(0.1, 0.5)),
            };
            let others: &[fn(&mut Self, f32) -> SharedShape] = &[
                |_, size| SharedShape::ball(size),
                |own, size| SharedShape::capsule_y(size, own.number(0.1, 0.5)),
                |own, size| SharedShape::new(Cuboid::new(own.vector(1.).abs() * size + Vector::splat(0.05))),
                |own, size| SharedShape::segment(own.vector(size), own.vector(size)),
                |own, size| SharedShape::triangle(own.vector(size), own.vector(size), own.vector(size)),
            ];
            let other = others[i % (others.len() - usize::from(FLAT))](self, size);
            let turns = [i.is_multiple_of(2), i % 7 < 4]
                .map(|upright| if upright { Rotation::IDENTITY } else { self.turned() });
            let [near, at] = [self.vector(size + 1.), self.vector(5.)];
            (Pose::from_parts(at + near, turns[0]), own, Pose::from_parts(at, turns[1]), other)
        }
    }

    #[test]
    fn it_is_as_far_as_rapier_says() {
        let mut chance = Chance(Random::new(3));
        let (mut apart, mut inside) = (0, 0);
        for i in 0..20_000 {
            let (from, own, at, other) = chance.pair(i);
            let round = Round::new(&from, &*own).unwrap().seen_from(&at);
            let Some(near) = round.nearest(&*other) else { continue };
            let seen = at.inv_mul(&from);
            let Ok(Some(right)) = DefaultQueryDispatcher.contact(&seen, &*other, &*own, 1000.) else { continue };
            // In each other there is more than one way out, and Rapier takes another one now and then.
            if right.dist < 0. {
                inside += 1;
                assert!(near.distance < 1e-3, "{i}: {} and not {}", near.distance, right.dist);
                continue;
            }
            apart += 1;
            // Two places that far apart exist, and Rapier knows none that are closer.
            let fine = 1e-5 * (1. + at.translation.length() + near.point.length());
            assert!(other.distance_to_local_point(near.point, true) < fine, "{i}: {} is not on it", near.point);
            let end = near.point + near.normal * (near.distance + round.radius);
            let (own, _) = between_lines(round.line, [end; 2]);
            assert!(own.distance(end) < fine, "{i}: {end} is not in the middle of it");
            assert!(near.distance < right.dist + fine, "{i}: {} and not {}", near.distance, right.dist);
        }
        assert!(apart > 8000 && inside > 500, "{apart} {inside}");
    }

    #[test]
    fn it_stops_where_rapier_says() {
        let mut chance = Chance(Random::new(4));
        let gap = 0.01;
        let (mut stops, mut free) = (0, 0);
        for i in 0..20_000 {
            let (from, own, at, other) = chance.pair(i);
            let motion = chance.vector(2.);
            let round = Round::new(&from, &*own).unwrap().seen_from(&at);
            // Whoever is in something already is another question.
            if round.nearest(&*other).is_none_or(|near| near.distance < 2. * gap) {
                continue;
            }
            let options = ShapeCastOptions { target_distance: gap, ..ShapeCastOptions::with_max_time_of_impact(1.) };
            let seen = at.inv_mul(&from);
            let way = at.rotation.inverse() * motion;
            let right = DefaultQueryDispatcher.cast_shapes(&seen, way, &*other, &*own, options).unwrap();
            let least = |most: f32| {
                let places = (0..=200).map(|part| round.moved(way * (most * part as f32 / 200.)));
                places.filter_map(|at| at.nearest(&*other)).map(|near| near.distance).fold(f32::MAX, f32::min)
            };
            match round.go(way, &*other, gap, 1.) {
                Some(Way::Stops(time, near)) => {
                    stops += 1;
                    assert!((near.distance - gap).abs() < 1.1e-2 * gap + 1e-4, "{i}: it stops {} away", near.distance);
                    assert!(least(time) > gap - 1e-4, "{i}: it was closer before {time}");
                    // Who only brushes past something is stopped by one and not by the other.
                    if let Some(right) = right.filter(|_| least(1.) < 0.) {
                        let there = round.moved(way * right.time_of_impact).nearest(&*other).unwrap().distance;
                        assert!((there - gap).abs() < 5e-3, "{i}: {time}, and not {there} away");
                    }
                }
                Some(Way::Free) => {
                    free += 1;
                    assert!(least(1.) > gap - 1e-4, "{i}: it goes through");
                }
                None => panic!("{i}: nobody knows"),
            }
        }
        assert!(stops > 800 && free > 3000, "{stops} {free}");
    }

    #[test]
    fn what_is_beside_a_wall_touches_it_in_the_middle() {
        let wall = Cuboid::new(Vector::splat(500.));
        let middle = Vector::X * 501.;
        let round = Round { line: [middle - Vector::Y * 0.5, middle + Vector::Y * 0.5], radius: 0.4 };
        let near = round.nearest(&wall).unwrap();
        assert!((near.distance - 0.6).abs() < 1e-4 && near.normal == Vector::X, "{}", near.distance);
        assert!(near.point.y.abs() < 1e-4, "{}", near.point);
        // Beside somebody as tall too.
        let other = Capsule::new_y(0.5, 0.4);
        let near = round.moved(-Vector::X * 500.).nearest(&other).unwrap();
        assert!((near.distance - 0.2).abs() < 1e-4 && near.point.y.abs() < 1e-4);
        // Who is in the middle of something has no nearest place.
        assert!(round.moved(-middle).nearest(&wall).is_none());
    }
}
