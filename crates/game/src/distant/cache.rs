//! One independently checked file per tile. The length limit applies before
//! reading a file into memory. The codecs also bound their expanded sizes.
use super::{Cached, FarModel, Fault, Inputs, Path, Picture, Request, Result, StateHash, Tile, Trees};
use std::fs;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"AEfar001";
const LIMIT: u64 = 320 << 20;

fn bad(cause: &str) -> Fault {
    Fault::new(format!("distant scenery {cause}")).fix("run agentengine cook --far or export the game again")
}

fn check(bytes: &[u8]) -> u64 {
    let mut hash = StateHash::new();
    hash.bytes(bytes);
    hash.finish()
}

impl Picture {
    fn encode(&self, key: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::from(MAGIC.as_slice());
        bytes.extend(key.to_le_bytes());
        let mut put = |part: &[u8]| -> Result<()> {
            let size = u32::try_from(part.len()).map_err(|_| bad("is too big for one file"))?;
            bytes.extend(size.to_le_bytes());
            bytes.extend(part);
            Ok(())
        };
        for model in [&self.ground, &self.walls] {
            put(&model.as_ref().map(FarModel::encode).transpose()?.unwrap_or_default())?;
        }
        put(&self.trees.encode()?)?;
        bytes.extend(check(&bytes).to_le_bytes());
        if bytes.len() as u64 > LIMIT {
            return Err(bad("exceeds 320 MiB in a single tile").fix("use smaller cells or fewer distant models"));
        }
        Ok(bytes)
    }

    fn decode(bytes: &[u8], key: u64) -> Result<Self> {
        let short = || bad("ends early");
        let n = bytes.len().checked_sub(8).ok_or_else(short)?;
        let (data, sum) = bytes.split_at(n);
        let mut rest = data.strip_prefix(MAGIC).ok_or_else(|| bad("has an unknown version"))?;
        rest = rest.strip_prefix(&key.to_le_bytes()).ok_or_else(|| bad("is out of date"))?;
        if check(data).to_le_bytes() != sum {
            return Err(bad("has changed on disk"));
        }
        let mut take = || -> Result<&[u8]> {
            let size = u32::from_le_bytes(*rest.first_chunk().ok_or_else(short)?) as usize;
            let (part, more) = rest[4..].split_at_checked(size).ok_or_else(short)?;
            rest = more;
            Ok(part)
        };
        let model = |part: &[u8]| (!part.is_empty()).then(|| FarModel::decode(part)).transpose();
        let ground = model(take()?)?;
        let walls = model(take()?)?;
        let trees = Trees::decode(take()?)?;
        if !rest.is_empty() {
            return Err(bad("has bytes after the last tree"));
        }
        Ok(Self { ground, walls, trees })
    }
}

impl Inputs {
    fn load(&self, request: &Request) -> Result<(Cached, Vec<u8>)> {
        let path = self.root.join(request.tile.name());
        let file = fs::File::open(&path)?;
        if file.metadata()?.len() > LIMIT {
            return Err(bad("exceeds the limit of 320 MiB"));
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(bad("grew during the read"));
        }
        let picture = Picture::decode(&bytes, request.key)?;
        Ok((Cached { key: request.key, picture }, bytes))
    }

    pub(super) fn tile(&self, request: &Request) -> Result<(Cached, Vec<u8>)> {
        match self.load(request) {
            Ok(item) => return Ok(item),
            Err(fault) if self.packed && !self.layered => {
                return Err(fault
                    .at(format!("far/{}/{}", self.files.name(), request.tile.name()), 0)
                    .fix("export the game again and keep the far folder beside the matching assets.pack"));
            }
            Err(_) => {}
        }
        let picture = agentengine_land::Store::on_worker(|| self.bake(request)).map_err(|fault| Fault {
            cause: format!("map {}, {}: {}", self.files.name(), request.tile.name(), fault.cause),
            ..fault
        })?;
        let bytes = picture.encode(request.key)?;
        // A player can use a read-only installation. Keep a replacement tile in
        // this session, leaving the exported stock copy available to other sessions.
        if !self.packed {
            write(&self.root, request.tile, &bytes)?;
        }
        Ok((Cached { key: request.key, picture }, bytes))
    }
}

/// Readers can continue to open the previous file until its replacement is complete.
pub(super) fn write(root: &Path, tile: Tile, bytes: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let to = root.join(tile.name());
    let temp = to.with_extension(format!("{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let save = || -> std::io::Result<()> {
        fs::create_dir_all(root)?;
        let mut file = fs::File::create_new(&temp)?;
        let done = file.write_all(bytes);
        drop(file);
        done.and_then(|()| fs::rename(&temp, &to)).inspect_err(|_| drop(fs::remove_file(&temp)))
    };
    save().map_err(|e| {
        Fault::from(e)
            .at(to.display().to_string(), 0)
            .fix("make room for the distant scenery and check that the folder is writable")
    })
}
