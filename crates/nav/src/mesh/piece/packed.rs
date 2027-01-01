//! Triangles as a short text in a save. Level geometry has few different coordinates, and the ground of blocks has hardly
//! any, so each is written once and the corners only point to it. Nothing is rounded.
use super::Piece;

/// Five bits of a number each, and one that says whether more follow.
const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
/// Shorter lists of numbers are left as they are: somebody can read them.
const FEW: usize = 32;

fn put(text: &mut String, mut number: u32) {
    while number >= 32 {
        text.push(char::from(LETTERS[(number & 31 | 32) as usize]));
        number >>= 5;
    }
    text.push(char::from(LETTERS[number as usize]));
}

struct Numbers<'a>(&'a [u8]);

impl Iterator for Numbers<'_> {
    type Item = u32;
    fn next(&mut self) -> Option<u32> {
        let (mut number, mut shift) = (0u64, 0);
        loop {
            let (letter, rest) = self.0.split_first()?;
            self.0 = rest;
            let bits = match letter {
                b'A'..=b'Z' => letter - b'A',
                b'a'..=b'z' => letter - b'a' + 26,
                b'0'..=b'9' => letter - b'0' + 52,
                b'-' => 62,
                b'_' => 63,
                _ => return None,
            };
            number |= u64::from(bits & 31) << shift;
            if bits < 32 {
                return number.try_into().ok();
            }
            shift += 5;
            if shift > 30 {
                return None;
            }
        }
    }
}

impl Piece {
    /// The same without its triangles, and these as a text. `None` if that is not worth it.
    pub(in crate::mesh) fn packed(&self) -> Option<(Self, String)> {
        if self.triangles.len() < FEW * 3 || !self.vertices.len().is_multiple_of(3) {
            return None;
        }
        let mut text = String::with_capacity(self.vertices.len() * 2 + self.triangles.len());
        let mut places = Vec::with_capacity(self.vertices.len());
        for axis in 0..3 {
            let own = || self.vertices.iter().skip(axis).step_by(3).map(|number| number.to_bits());
            let mut all: Vec<u32> = own().collect();
            all.sort_unstable();
            all.dedup();
            put(&mut text, all.len() as u32);
            let mut last = 0;
            for bits in &all {
                put(&mut text, bits - last);
                last = *bits;
            }
            places.push(own().map(|bits| all.partition_point(|known| *known < bits) as u32).collect::<Vec<_>>());
        }
        put(&mut text, places[0].len() as u32);
        places.iter().flatten().for_each(|place| put(&mut text, *place));
        let mut last = 0u32;
        for index in &self.triangles {
            // Close to the one before, in either direction.
            let step = index.wrapping_sub(last) as i32;
            put(&mut text, (step << 1 ^ step >> 31) as u32);
            last = *index;
        }
        let rest = Self {
            vertices: Vec::new(),
            triangles: Vec::new(),
            area: self.area.clone(),
            solid: self.solid,
            two_sided: self.two_sided,
            zone: self.zone,
            grid: None,
        };
        Some((rest, text))
    }

    /// Take back the triangles. `None` if the text is none of [`packed`](Self::packed).
    pub(in crate::mesh) fn unpack(&mut self, text: &str) -> Option<()> {
        let mut numbers = Numbers(text.as_bytes());
        let mut axes = Vec::with_capacity(3);
        for _ in 0..3 {
            let count = numbers.next()?;
            let (mut all, mut last) = (Vec::new(), 0u32);
            for _ in 0..count {
                last = last.checked_add(numbers.next()?)?;
                all.push(f32::from_bits(last));
            }
            axes.push(all);
        }
        let count = numbers.next()? as usize;
        // Each has a letter at least, so nobody makes more than the text has.
        if count.checked_mul(3)? > numbers.0.len() {
            return None;
        }
        let mut vertices = vec![0.; count * 3];
        for (axis, all) in axes.iter().enumerate() {
            for at in 0..count {
                vertices[at * 3 + axis] = *all.get(numbers.next()? as usize)?;
            }
        }
        let (mut triangles, mut last) = (Vec::new(), 0u32);
        while !numbers.0.is_empty() {
            let step = numbers.next()?;
            last = last.wrapping_add(step >> 1 ^ (step & 1).wrapping_neg());
            triangles.push(last);
        }
        (self.vertices, self.triangles) = (vertices, triangles);
        Some(())
    }
}

#[test]
fn triangles_come_back_from_a_text_to_the_last_bit() {
    use agentengine_core::Vec3;
    let mut seed = 7u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed >> 8
    };
    for round in 0..50 {
        let scale = [1., 0.1, 1e-20, 1e20][round % 4];
        let count = 40 + next() % 200;
        let points: Vec<Vec3> =
            (0..count).map(|_| Vec3::from([0; 3].map(|_| (next() % 99) as f32 * scale - 7. * scale))).collect();
        let corners: Vec<u32> = (0..300).map(|_| next() % count).collect();
        let mut piece = Piece::triangles(&points, &corners).area("mud").solid();
        // Zero has two forms, and a hash knows both.
        piece.vertices[4] = -0.;
        let (mut rest, text) = piece.packed().unwrap();
        assert!(rest.triangles.is_empty() && rest.vertices.is_empty());
        rest.unpack(&text).unwrap();
        assert_eq!(rest, piece);
        assert!(rest.vertices.iter().zip(&piece.vertices).all(|(a, b)| a.to_bits() == b.to_bits()));
        for end in 0..text.len().min(300) {
            let _ = rest.clone().unpack(&text[..end]);
        }
        assert!(rest.clone().unpack(&text.replace(&text[9..10], "é")).is_none());
    }
    assert!(Piece::default().unpack("___________").is_none() && Piece::default().unpack("AAA______").is_none());
    let crate_ = Piece::block(agentengine_core::Aabb::new(Vec3::ZERO, Vec3::ONE));
    assert!(crate_.packed().is_none(), "a box stays as it is");
}
