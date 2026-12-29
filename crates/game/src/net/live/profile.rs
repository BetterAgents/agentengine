//! Voice settings are adjacent to, never part of, the player's reflected
//! profile. Only a voice-enabled player opens these files. No private seed
//! enters a roster, a diagnostic, or the asset digest.
use super::{Fault, Result};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 4096;
type Key = [u8; 32];

pub(super) struct Profile {
    file: PathBuf,
    blocked: BTreeSet<Key>,
    // A packaged lobby already holds this lock. A standalone room owns it.
    _owner: Option<agentengine_platform::Profile>,
}

fn problem() -> Fault {
    Fault::new("the local voice profile could not be read or saved")
        .fix("check the private player folder and its permissions, or restore the voice profile from a backup")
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

fn create(path: &Path, data: &[u8]) -> Result {
    let mut options = File::options();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|_| problem())?;
    if file.write_all(data).and_then(|()| file.sync_all()).is_err() {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(problem());
    }
    Ok(())
}

fn random() -> Result<Key> {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|_| {
        Fault::new("cannot create a private voice identity").fix("restart the game when system randomness is available")
    })?;
    Ok(seed)
}

impl Profile {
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
        let file = dir.join("blocked");
        let bytes = read(&file, LIMIT * 32)?.unwrap_or_default();
        let (keys, partial) = bytes.as_chunks::<32>();
        if !partial.is_empty() {
            return Err(problem());
        }
        let seed = dir.join("identity");
        let key = match read(&seed, 32)? {
            Some(bytes) => bytes.try_into().map_err(|_| problem())?,
            None => {
                let key = random()?;
                create(&seed, &key)?;
                key
            }
        };
        Ok((Self { file, blocked: keys.iter().copied().collect(), _owner: owner }, key))
    }

    pub fn contains(&self, public: &Key) -> bool {
        self.blocked.contains(blake3::hash(public).as_bytes())
    }

    pub fn block(&mut self, public: &Key, on: bool) -> Result {
        if self.contains(public) == on {
            return Ok(());
        }
        let key = *blake3::hash(public).as_bytes();
        if on && self.blocked.len() >= LIMIT {
            return Err(Fault::new("the voice block list is full").fix("unblock another player before adding a block"));
        }
        let mut next = self.blocked.clone();
        if on {
            next.insert(key);
        } else {
            next.remove(&key);
        }
        let temp = self.file.with_extension(blake3::hash(&random()?).to_hex().as_str());
        create(&temp, &next.iter().flatten().copied().collect::<Vec<_>>())?;
        if fs::rename(&temp, &self.file).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(problem());
        }
        self.blocked = next;
        Ok(())
    }
}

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
