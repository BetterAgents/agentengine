//! Who this player is in a room, and whom they do not want to hear. It lies
//! beside, never in, the player's reflected profile. No private seed enters
//! a roster, a diagnostic, or the asset digest.
use super::{Fault, Result};
#[cfg(feature = "voice")]
use std::{collections::BTreeSet, path::PathBuf};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
    sync::Once,
};

#[cfg(feature = "voice")]
const LIMIT: usize = 4096;
type Key = [u8; 32];

pub(super) struct Profile {
    #[cfg(feature = "voice")]
    file: PathBuf,
    #[cfg(feature = "voice")]
    blocked: BTreeSet<Key>,
    // A packaged lobby already holds this lock. A standalone room owns it.
    _owner: Option<agentengine_platform::Profile>,
    // Two copies in one room need two keys. The first holds the lasting one.
    _lock: Option<File>,
}

fn problem() -> Fault {
    Fault::new("the room profile of this player could not be read or saved, so each room takes them for somebody new")
        .fix("check the private player folder and its permissions, or restore the room profile from a backup")
}

fn read(file: &Path, max: usize) -> Result<Option<Vec<u8>>> {
    match file.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(problem()),
    }
    let mut bytes = Vec::new();
    File::open(file).and_then(|input| input.take(max as u64 + 1).read_to_end(&mut bytes)).map_err(|_| problem())?;
    if bytes.len() > max {
        return Err(problem());
    }
    Ok(Some(bytes))
}

/// The old file or the new one, never a part of it. Nobody else on this computer may read it.
fn replace(path: &Path, data: &[u8]) -> Result<()> {
    let temp = path.with_extension(blake3::hash(&random()?).to_hex().as_str());
    let mut options = File::options();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    crate::disk::replace(&options, &temp, path, data).map_err(|_| problem())
}

#[cfg(feature = "voice")]
fn blocks(file: &Path) -> Result<BTreeSet<Key>> {
    let bytes = read(file, LIMIT * 32)?.unwrap_or_default();
    let (keys, partial) = bytes.as_chunks::<32>();
    if !partial.is_empty() {
        return Err(problem());
    }
    Ok(keys.iter().copied().collect())
}

/// The file that this copy holds, or None if another one has it. A disk
/// without locks cannot tell, so the lasting key is used there.
fn hold(path: &Path) -> Result<Option<File>> {
    let file = File::options().write(true).create(true).truncate(false).open(path).map_err(|_| problem())?;
    match file.try_lock() {
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        _ => Ok(Some(file)),
    }
}

pub(super) fn random() -> Result<Key> {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|_| {
        Fault::new("cannot create a private identity").fix("restart the game when system randomness is available")
    })?;
    Ok(seed)
}

impl Profile {
    /// Files that cannot be read cost this player the voice and what a game
    /// has kept for them, not the room. Without the block list nobody may be heard.
    pub fn enter(name: &'static str, folder: &Path, player: Option<&Path>) -> Result<(Result<Self>, Key)> {
        match Self::open(name, folder, player) {
            Ok((profile, seed)) => Ok((Ok(profile), seed)),
            Err(fault) => Ok((Err(fault), random()?)),
        }
    }

    pub fn open(name: &'static str, folder: &Path, player: Option<&Path>) -> Result<(Self, Key)> {
        let mut owner = None;
        let player = if let Some(file) = player {
            file.to_owned()
        } else if cfg!(all(feature = "packaged", not(test))) {
            let held = agentengine_platform::GameFolders { name, old: None }.open_game()?;
            let file = held.path().join(crate::player::FILE);
            owner = Some(held);
            file
        } else {
            folder.join(".x/saves").join(crate::player::FILE)
        };
        // A caller can place more than one game or profile in the same folder.
        let game = blake3::hash(name.as_bytes()).to_hex();
        let dir = player.with_added_extension("voice").join(game.as_str());
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).map_err(|_| problem())?;
        if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err(problem());
        }
        #[cfg(feature = "voice")]
        let file = dir.join("blocked");
        #[cfg(feature = "voice")]
        let blocked = blocks(&file)?;
        let lock = hold(&dir.join("lock"))?;
        let seed = dir.join("identity");
        let key = if lock.is_none() {
            static TOLD: Once = Once::new();
            TOLD.call_once(|| {
                eprintln!(
                    "another copy of {name} uses the identity of this folder, so this one is somebody new in each room \
                     until it closes"
                );
            });
            random()?
        } else if let Some(bytes) = read(&seed, 32)? {
            bytes.try_into().map_err(|_| problem())?
        } else {
            let key = random()?;
            replace(&seed, &key)?;
            key
        };
        let profile = Self {
            #[cfg(feature = "voice")]
            file,
            #[cfg(feature = "voice")]
            blocked,
            _owner: owner,
            _lock: lock,
        };
        Ok((profile, key))
    }

    #[cfg(all(test, feature = "voice", not(feature = "packaged")))]
    pub fn file(&self) -> &Path {
        &self.file
    }

    #[cfg(feature = "voice")]
    pub fn contains(&self, public: &Key) -> bool {
        self.blocked.contains(blake3::hash(public).as_bytes())
    }

    #[cfg(feature = "voice")]
    pub fn block(&mut self, public: &Key, on: bool) -> Result {
        let key = *blake3::hash(public).as_bytes();
        // Another copy may have written since. Keep its blocks.
        let mut next = blocks(&self.file)?;
        if next.contains(&key) == on {
            self.blocked = next;
            return Ok(());
        }
        if on && next.len() >= LIMIT {
            return Err(Fault::new("the voice block list is full").fix("unblock another player before adding a block"));
        }
        if on {
            next.insert(key);
        } else {
            next.remove(&key);
        }
        replace(&self.file, &next.iter().flatten().copied().collect::<Vec<_>>())?;
        self.blocked = next;
        Ok(())
    }
}

#[cfg(feature = "voice")]
#[test]
fn blocks_belong_to_a_game_profile_and_only_its_verified_public_identifiers() -> Result {
    let root = tempfile::tempdir()?;
    let open = |name| Profile::open(name, root.path(), None);
    let (mut profile, seed) = open("local")?;
    profile.block(&[9; 32], true)?;
    assert_ne!(fs::read(&profile.file)?, [9; 32]);
    drop(profile);
    let (mut reopened, same) = open("local")?;
    assert!(seed == same);
    assert!(reopened.contains(&[9; 32]));
    assert!(!reopened.contains(&[8; 32]));
    let (other, different) = open("second")?;
    assert!(seed != different);
    assert!(!other.contains(&[9; 32]));
    reopened.block(&[9; 32], false)?;
    assert!(!open("local")?.0.contains(&[9; 32]));
    fs::write(&reopened.file, [0; 31])?;
    assert!(open("local").is_err());
    Ok(())
}
