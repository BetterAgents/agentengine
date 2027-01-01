//! Who is in a room, by a name that stays when they come back.
use super::{HOST, PLAYERS, PeerId};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Key, Reader, Reflect, Value};
use std::collections::BTreeMap;

/// The same player each time they come into this world, whatever their number is then, so that the game can give them
/// their character back. Keep what belongs to them in the state, such as in a `BTreeMap<Who, Character>`.
///
/// Only the host has it. It is no [`Wire`](super::Wire), so no view, message or sampled field can take it to a guest. It
/// is nothing that the player has said about themselves, and in another world they are somebody else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Reflect)]
pub struct Who(pub u64);

impl Key for Who {
    fn text(&self) -> String {
        self.0.to_string()
    }
    fn parse(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }
}

impl Who {
    /// From the key that the player has proved. Guests can know the keys of others where they talk, but not the salt.
    #[cfg(feature = "p2p")]
    pub(super) fn of(salt: &str, key: &[u8; 32]) -> Self {
        let hash = blake3::keyed_hash(blake3::hash(salt.as_bytes()).as_bytes(), key);
        Self(u64::from_le_bytes(*hash.as_bytes().first_chunk().expect("a hash has 32 bytes")))
    }
}

/// No world sees so many guests, and a room that could take no more would end.
const MOST: PeerId = PeerId::MAX / 2;

/// What a saved game of a room says beside the state. Whoever goes on with it knows who was there.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub(crate) struct Crew {
    /// Random, and the same as long as the world lives.
    pub salt: String,
    /// The number of the next guest. No number is given twice, because the state can still have the old ones.
    pub next: PeerId,
    pub here: BTreeMap<PeerId, Who>,
}

impl Crew {
    pub fn read(value: &Value) -> Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let mut reader = Reader::tolerant();
        let read = Self::from_value(value, &mut reader);
        let bad = || Fault::new("invalid `room` in the saved state").fix("use an intact save");
        reader.finish().map_err(|_| bad())?;
        let crew = read.ok_or_else(bad)?;
        let fits =
            crew.next <= MOST && crew.here.keys().all(|&id| id >= HOST && id < crew.next) && crew.here.len() <= PLAYERS;
        if fits { Ok(Some(crew)) } else { Err(bad()) }
    }
}
