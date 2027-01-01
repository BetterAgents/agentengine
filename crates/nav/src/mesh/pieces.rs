//! The pieces of a mesh, with what would cost a walk over all their triangles to ask again. So a change only costs
//! as much as the pieces that it touches.
use super::Piece;
use agentengine_core::Vec3;
use agentengine_reflect::{Reflect, StateHash, state_hash};
use std::collections::BTreeMap;

pub(super) type Bounds = Option<(Vec3, Vec3)>;

/// Nobody can change a piece in place, or what is known of it would be wrong.
#[derive(Clone, Debug, Default)]
pub(super) struct Pieces {
    all: BTreeMap<String, Piece>,
    /// Of each piece, in the same order.
    known: BTreeMap<String, Known>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Known {
    bounds: Bounds,
    hash: u64,
}

impl Known {
    fn new(piece: &Piece) -> Self {
        let mut hash = StateHash::new();
        piece.hash_state(&mut hash);
        if let Some(grid) = &piece.grid {
            hash.word(state_hash(grid.as_ref()));
        }
        Self { bounds: piece.bounds(), hash: hash.finish() }
    }
}

impl Pieces {
    pub(super) fn all(&self) -> &BTreeMap<String, Piece> {
        &self.all
    }
    /// Gives back the one that had this name. `None` takes it away.
    pub(super) fn set(&mut self, name: &str, piece: Option<Piece>) -> Option<Piece> {
        match piece {
            Some(piece) => {
                self.known.insert(name.to_owned(), Known::new(&piece));
                self.all.insert(name.to_owned(), piece)
            }
            None => {
                self.known.remove(name);
                self.all.remove(name)
            }
        }
    }
    /// See [`Piece::bounds`]. `None` also if there is no piece of this name.
    pub(super) fn bounds(&self, name: &str) -> Bounds {
        self.known.get(name)?.bounds
    }
    pub(super) fn with_bounds(&self) -> impl Iterator<Item = (&String, &Piece, Bounds)> {
        self.all.iter().zip(self.known.values()).map(|((name, piece), known)| (name, piece, known.bounds))
    }
    pub(super) fn hash_state(&self, hash: &mut StateHash) {
        hash.word(self.known.len() as u64);
        for (name, known) in &self.known {
            name.hash_state(hash);
            hash.word(known.hash);
        }
    }
}

impl From<BTreeMap<String, Piece>> for Pieces {
    fn from(all: BTreeMap<String, Piece>) -> Self {
        let known = all.iter().map(|(name, piece)| (name.clone(), Known::new(piece))).collect();
        Self { all, known }
    }
}

/// The rest follows from the pieces.
impl PartialEq for Pieces {
    fn eq(&self, other: &Self) -> bool {
        self.all == other.all
    }
}

#[test]
fn what_is_known_of_pieces_is_what_they_are() {
    use agentengine_core::{Aabb, Transform3D, Vec2};
    let block = |x: f32, size: f32| Piece::block(Aabb::new(Vec3::new(x, 0., 0.), Vec3::splat(size)));
    let hill = |height| Piece::heights(Transform3D::IDENTITY, Vec2::splat(4.), 2, vec![0., 1., height, 0.]);
    let hash = |pieces: &Pieces| {
        let mut hash = StateHash::new();
        pieces.hash_state(&mut hash);
        hash.finish()
    };
    let mut pieces = Pieces::default();
    let mut seen = std::collections::BTreeSet::from([hash(&pieces)]);
    for (name, piece) in [
        ("b", Some(block(0., 1.))),
        ("a", Some(block(3., 1.))),
        ("b", Some(block(0., 2.))),
        ("b", Some(block(0., 2.).area("mud"))),
        ("c", Some(hill(2.))),
        ("c", Some(hill(3.))),
        ("a", None),
    ] {
        pieces.set(name, piece);
        let fresh = Pieces::from(pieces.all.clone());
        assert_eq!(pieces.known, fresh.known, "after `{name}`");
        assert_eq!(pieces.bounds(name), pieces.all.get(name).and_then(Piece::bounds));
        assert!(seen.insert(hash(&pieces)), "the change of `{name}` did not reach the hash");
    }
    let names: Vec<_> = pieces.with_bounds().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(names, ["b", "c"]);
}
