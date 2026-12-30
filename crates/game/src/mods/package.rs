//! AMOD1, then two little-endian u32 lengths, then mod.toml and an ACP1 file layer.
//! Discovery reads the declaration alone. Only selection opens the complete file layer.
use super::{Identity, Manifest, bad, named};
use agentengine_assets::{Assets, Font, Kind, Text};
use agentengine_core::{Fault, Result, portable::mod_name};
use agentengine_render::Function;
use agentengine_scene::{Overlay, target};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 5] = b"AMOD1";
const HEADER: usize = 13;
pub(super) const MANIFEST: usize = 64 << 10;
pub(super) const LIMIT: usize = 512 << 20;

pub(super) fn plain(path: &Path) -> Result<fs::Metadata> {
    let data = fs::symlink_metadata(path).map_err(|e| named(e.into(), path))?;
    if data.is_symlink() || !(data.is_file() || data.is_dir()) {
        return Err(named(bad("expected an ordinary file or directory, without links"), path));
    }
    Ok(data)
}

pub(super) fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = plain(path)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(named(bad(format!("expected a file no larger than {limit} bytes")), path));
    }
    let file = File::open(path).map_err(|e| named(e.into(), path))?;
    read_rest(path, file, &[], meta.len() as usize)
}

fn read_rest(path: &Path, mut file: File, prefix: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| named(bad("not enough memory for this file"), path))?;
    bytes.extend_from_slice(prefix);
    bytes.resize(size, 0);
    file.read_exact(&mut bytes[prefix.len()..]).map_err(|e| named(e.into(), path))?;
    if file.read(&mut [0])? != 0 {
        return Err(named(bad("the file changed size while reading it"), path));
    }
    Ok(bytes)
}

pub(super) fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp =
        path.with_file_name(format!(".mod-{}-{}.part", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| named(e.into(), &temp))?;
    let done = file.write_all(bytes).and_then(|()| file.sync_all()).and_then(|()| {
        drop(file);
        fs::rename(&temp, path)
    });
    if done.is_err() {
        let _ = fs::remove_file(temp);
    }
    done.map_err(|e| named(e.into(), path))
}

/// Whether a pack may be written there: over nothing but another pack.
pub(super) fn has_room(path: &Path) -> Result<()> {
    if path.extension() != Some("mod".as_ref()) {
        return Err(named(bad("the file of a pack ends in .mod"), path));
    }
    if fs::symlink_metadata(path).is_err() {
        return Ok(());
    }
    let mut head = [0; MAGIC.len()];
    if plain(path)?.is_file() && File::open(path)?.read_exact(&mut head).is_ok() && head == *MAGIC {
        return Ok(());
    }
    Err(Fault::new("something else than a pack is there already")
        .at(path.display().to_string(), 0)
        .fix("name another file"))
}

fn lengths(head: &[u8], total: u64) -> Result<[usize; 2]> {
    let wrong = || bad("invalid AMOD1 header or section lengths");
    let fields = head.strip_prefix(MAGIC).and_then(|rest| rest.first_chunk::<8>()).ok_or_else(wrong)?;
    let [a, b] = *fields.as_chunks::<4>().0.first_chunk::<2>().ok_or_else(wrong)?;
    let [text, files] = [a, b].map(|field| u32::from_le_bytes(field) as usize);
    if text == 0 || text > MANIFEST || files > LIMIT || total > LIMIT as u64 || total != (HEADER + text + files) as u64
    {
        return Err(wrong());
    }
    Ok([text, files])
}

pub(super) fn declaration(bytes: &[u8]) -> Result<Manifest> {
    Manifest::parse(std::str::from_utf8(bytes).map_err(|_| bad("mod.toml is not UTF-8"))?)
}

pub(super) fn inspect(path: &Path, name: &str) -> Result<Manifest> {
    let info = plain(path)?;
    let manifest = if info.is_dir() && !cfg!(feature = "packaged") {
        declaration(&read_file(&path.join("mod.toml"), MANIFEST)?)?
    } else {
        let mut file = File::open(path)?;
        let mut head = [0u8; HEADER];
        file.read_exact(&mut head).map_err(|_| bad("short AMOD1 header"))?;
        let [length, _] = lengths(&head, info.len())?;
        let mut text = vec![0; length];
        file.read_exact(&mut text).map_err(|_| bad("short mod.toml in pack"))?;
        declaration(&text)?
    };
    if manifest.name != name {
        return Err(bad(format!("installed as `{name}`, but mod.toml declares `{}`", manifest.name)));
    }
    Ok(manifest)
}

/// Whether anything lies beside the assets that may be a mod. Opens none.
pub(crate) fn any_installed(root: &Path) -> bool {
    let (found, faults) = candidates(root, None, None);
    !found.is_empty() || !faults.is_empty()
}

/// A folder or pack that may be a mod.
pub(super) struct Candidate {
    pub name: String,
    pub path: PathBuf,
    pub usable: Result<()>,
}

/// All of them by their names in lower case, and what is wrong with the directories themselves.
pub(super) fn candidates(
    root: &Path,
    player: Option<&Path>,
    selection: Option<&super::Selection>,
) -> (BTreeMap<String, Candidate>, Vec<Fault>) {
    let mut found = BTreeMap::<String, Candidate>::new();
    let mut faults = Vec::new();
    let mut seen = Vec::new();
    for parent in [Some(root), player].into_iter().flatten() {
        let base = parent.join("mods");
        let paths = entries(&base, &mut seen).unwrap_or_else(|fault| {
            faults.push(named(fault, &base));
            Vec::new()
        });
        for path in paths {
            let Some(file) = path.file_name().and_then(|n| n.to_str()).filter(|s| !s.starts_with('.')) else {
                continue;
            };
            let name = file.strip_suffix(".mod").unwrap_or(file).to_owned();
            if selection.is_some_and(|s| !s.active.iter().any(|c| c.name.eq_ignore_ascii_case(&name))) {
                continue;
            }
            let usable = match installation(&path, &name, file) {
                Ok(true) => Ok(()),
                Ok(false) => continue,
                Err(fault) => Err(fault),
            };
            let key = name.to_ascii_lowercase();
            if let Some(first) = found.get_mut(&key) {
                let cause = format!("two installations of `{name}`, the other at {}", path.display());
                let fix = "keep only one folder or pack with this name in the two mods directories";
                first.usable = Err(Fault::new(cause).fix(fix));
            } else {
                found.insert(key, Candidate { name, path, usable });
            }
        }
    }
    (found, faults)
}

/// What lies in a mods directory, unless it is one of those `seen` before.
fn entries(base: &Path, seen: &mut Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !base.try_exists()? {
        return Ok(Vec::new());
    }
    if !plain(base)?.is_dir() {
        return Err(bad("expected a mods directory"));
    }
    let canonical = fs::canonicalize(base)?;
    if seen.contains(&canonical) {
        return Ok(Vec::new());
    }
    seen.push(canonical);
    Ok(fs::read_dir(base)?.map(|item| item.map(|item| item.path())).collect::<std::io::Result<_>>()?)
}

/// Whether this is a mod at all, and may be one.
fn installation(path: &Path, name: &str, file: &str) -> Result<bool> {
    let kind = fs::symlink_metadata(path)?.file_type();
    if kind.is_symlink() {
        return Err(bad("a mod installation cannot be a link"));
    }
    if kind.is_dir() {
        if cfg!(feature = "packaged") || !path.join("mod.toml").try_exists()? {
            return Ok(false);
        }
        if name != file {
            return Err(bad("a .mod must be a packed file"));
        }
    } else if !kind.is_file() || file == name {
        return Ok(false);
    }
    mod_name(name)?;
    Ok(true)
}

pub(super) struct Opened {
    #[cfg(not(feature = "packaged"))]
    pub stamps: Option<super::author::Stamps>,
    pub manifest: Manifest,
    pub assets: Assets,
    pub functions: Vec<Function>,
    pub identity: Identity,
    /// What it takes of [`LIMIT`].
    pub bytes: usize,
}

/// `root` is the folder of the game, where a development build keeps what it has cooked.
pub(super) fn open(path: &Path, root: &Path) -> Result<Opened> {
    #[cfg(feature = "packaged")]
    let _ = root;
    #[cfg(not(feature = "packaged"))]
    if plain(path)?.is_dir() {
        let (text, files, stamps) = super::author::cook(path, Some(&root.join(".x/mods")))?;
        let manifest = declaration(&text)?;
        let mut opened = validated(manifest, files, text.len())?;
        opened.stamps = Some(stamps);
        return Ok(opened);
    }
    // Check the small fixed header and both lengths before allocating even for a sparse file.
    let meta = plain(path)?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(bad("expected a .mod file of at most 512 MiB"));
    }
    let mut file = File::open(path)?;
    let mut head = [0; HEADER];
    file.read_exact(&mut head).map_err(|_| bad("short AMOD1 header"))?;
    lengths(&head, meta.len())?;
    from_bytes(read_rest(path, file, &head, meta.len() as usize)?)
}

pub(super) fn from_bytes(mut bytes: Vec<u8>) -> Result<Opened> {
    let [length, _] = lengths(&bytes, bytes.len() as u64)?;
    let first = HEADER + length;
    let manifest = declaration(&bytes[HEADER..first])?;
    bytes.drain(..first);
    validated(manifest, bytes, first)
}

fn validated(manifest: Manifest, bytes: Vec<u8>, other: usize) -> Result<Opened> {
    let mut allowance = LIMIT - other;
    if bytes.len() > allowance {
        return Err(bad("more than 512 MiB of mod files"));
    }
    let mut hash = blake3::Hasher::new();
    hash.update(b"AMOD1-files");
    for part in [&manifest.name, &manifest.version, &manifest.game, manifest.needs.as_ref().unwrap_or(&String::new())]
        .into_iter()
        .chain(&manifest.after)
    {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.update(&bytes);
    let identity = Identity {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        digest: hash.finalize().to_hex().to_string(),
    };
    let assets = Assets::from_mod_pack(bytes, &mut allowance)?;
    for path in assets.list(Kind::Font, "") {
        let font = assets.get::<Font>(&path)?;
        agentengine_canvas::FontBook::default().add_untrusted(&font.data, 0).map_err(|fault| fault.at(&path, 0))?;
    }
    let functions = super::surfaces::read(&assets)?;
    Ok(Opened {
        #[cfg(not(feature = "packaged"))]
        stamps: None,
        manifest,
        assets,
        functions,
        identity,
        bytes: LIMIT - allowance,
    })
}

/// Whether each text can be read at all, by what reads it when the game starts. What is in it depends on the game.
fn readable(assets: &Assets) -> Result<()> {
    for path in assets.list(Kind::Text, "") {
        // Without the file that it changes only the text itself is looked at.
        let whole = target(&path);
        let text = assets.get::<Text>(&path)?;
        let read = Overlay::new(&whole, None).put_bounded("", &whole, &text.0, &mut LIMIT.clone());
        read.map_err(|fault| Fault { file: path, ..fault })?;
    }
    Ok(())
}

/// Cook a mod folder into an installed pack at the explicit output path. Keep the destination
/// outside both discovery roots while developing, to avoid installing a name twice.
pub fn pack(folder: &Path, destination: &Path) -> Result<Identity> {
    let (text, files, _) = super::author::cook(folder, None)?;
    let manifest = declaration(&text)?;
    let total = HEADER + text.len() + files.len();
    if total > LIMIT {
        return Err(bad("the complete mod exceeds 512 MiB"));
    }
    let mut bytes = Vec::with_capacity(total);
    bytes.extend(MAGIC);
    for n in [text.len(), files.len()] {
        bytes.extend((n as u32).to_le_bytes());
    }
    bytes.extend(text);
    bytes.extend_from_slice(&files);
    let other = total - files.len();
    let opened = validated(manifest, files, other)?;
    readable(&opened.assets)?;
    publish(destination, &bytes)?;
    Ok(opened.identity)
}
