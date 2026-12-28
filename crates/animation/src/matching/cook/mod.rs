//! The binary form of a set of movements.
use super::Motions;
use agentengine_core::{Fault, Result};

const MAGIC: &[u8; 4] = b"AEMO";
const VERSION: u32 = 1;

impl Motions {
    /// Decode the bytes supplied by the game's library. All numbers are little endian.
    pub fn read(name: &str, bytes: &[u8]) -> Result<Self> {
        let set = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let set = set.strip_suffix(".motion").unwrap_or(set);
        let wrong = |why: &str| Fault::new(why).at(name, 0).fix(format!("cook again with `agentengine motions {set}`"));
        let Some(version) = bytes.strip_prefix(MAGIC).and_then(|rest| rest.first_chunk()) else {
            return Err(wrong("the motion file has no AEMO header and version"));
        };
        if u32::from_le_bytes(*version) != VERSION {
            return Err(wrong("the motion file has another version"));
        }
        Err(Fault::new("reading motions is not built yet")
            .at(name, 0)
            .fix("use `clip` or `clips` in the animation graph for now"))
    }
}

#[test]
fn another_version_names_the_set_to_cook() {
    for bytes in [b"".as_slice(), b"AEMO", b"AEMO\0\0\0\x01"] {
        let fault = Motions::read("motions/walks.motion", bytes).unwrap_err();
        assert_eq!(fault.fix, "cook again with `agentengine motions walks`");
    }
}
