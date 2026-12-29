//! AMOD1, then three little-endian u32 lengths, then mod.toml, optional Wasm and an ACP1 file layer.
//! Discovery reads the declaration alone. Only selection opens the complete file layer.
use super::{Identity, Manifest, bad, manifest::check_name, named};
use agentengine_assets::Assets;
use agentengine_core::{Fault, Result};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 5] = b"AMOD1";
const HEADER: usize = 17;
pub(super) const MANIFEST: usize = 64 << 10;
pub(super) const LIMIT: usize = 512 << 20;
pub(super) const CODE: usize = 16 << 20;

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

/// An installed mod, whether enabled or not. Its author and requests come from mod.toml.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    /// Authoring directory or installed .mod file.
    pub path: PathBuf,
    /// The declaration, with no rights applied.
    pub manifest: Manifest,
}

fn lengths(head: &[u8], total: u64) -> Result<[usize; 3]> {
    let wrong = || bad("invalid AMOD1 header or section lengths");
    let fields = head.strip_prefix(MAGIC).and_then(|rest| rest.first_chunk::<12>()).ok_or_else(wrong)?;
    let [a, b, c] = *fields.as_chunks::<4>().0.first_chunk::<3>().ok_or_else(wrong)?;
    let [text, code, files] = [a, b, c].map(|field| u32::from_le_bytes(field) as usize);
    if text == 0
        || text > MANIFEST
        || code > CODE
        || files > LIMIT
        || total > LIMIT as u64
        || total != (HEADER + text + code + files) as u64
    {
        return Err(wrong());
    }
    Ok([text, code, files])
}

pub(super) fn declaration(bytes: &[u8], code: Option<usize>) -> Result<Manifest> {
    let text = std::str::from_utf8(bytes).map_err(|_| bad("mod.toml is not UTF-8"))?;
    let manifest = Manifest::parse(text)?;
    if code.is_some_and(|len| (len > 0) != manifest.code.is_some()) {
        return Err(bad("the code section does not agree with mod.toml"));
    }
    Ok(manifest)
}

fn inspect(path: &Path, name: &str) -> Result<Installed> {
    let info = plain(path)?;
    let manifest = if info.is_dir() && !cfg!(feature = "packaged") {
        declaration(&read_file(&path.join("mod.toml"), MANIFEST)?, None)?
    } else {
        let mut file = File::open(path)?;
        let mut head = [0u8; HEADER];
        file.read_exact(&mut head).map_err(|_| bad("short AMOD1 header"))?;
        let [length, code, _] = lengths(&head, info.len())?;
        let mut text = vec![0; length];
        file.read_exact(&mut text).map_err(|_| bad("short mod.toml in pack"))?;
        declaration(&text, Some(code))?
    };
    if manifest.name != name {
        return Err(bad(format!("installed as `{name}`, but mod.toml declares `{}`", manifest.name)));
    }
    Ok(Installed { path: path.to_owned(), manifest })
}

/// List both roots in name order. No selection, asset cooking, code execution or profile writes.
pub fn discover(root: &Path, player: Option<&Path>) -> Result<Vec<Installed>> {
    candidates(root, player, None)?
        .into_iter()
        .map(|(name, path)| inspect(&path, &name).map_err(|f| named(f, &path)))
        .collect()
}

pub(super) fn candidates(
    root: &Path,
    player: Option<&Path>,
    selection: Option<&super::Selection>,
) -> Result<BTreeMap<String, PathBuf>> {
    let mut found = BTreeMap::new();
    let mut known = BTreeMap::new();
    let mut seen = Vec::new();
    for parent in [Some(root), player].into_iter().flatten() {
        let base = parent.join("mods");
        if !base.try_exists()? {
            continue;
        }
        if !plain(&base)?.is_dir() {
            return Err(named(bad("expected a mods directory"), &base));
        }
        let canonical = fs::canonicalize(&base)?;
        if seen.contains(&canonical) {
            continue;
        }
        seen.push(canonical);
        for item in fs::read_dir(&base)? {
            let item = item?;
            let path = item.path();
            let Some(file) = path.file_name().and_then(|n| n.to_str()).filter(|s| !s.starts_with('.')) else {
                continue;
            };
            let name = file.strip_suffix(".mod").unwrap_or(file);
            if selection.is_some_and(|s| !s.active.iter().any(|c| c.name.eq_ignore_ascii_case(name))) {
                continue;
            }
            let kind = item.file_type()?;
            if kind.is_symlink() {
                return Err(named(bad("a mod installation cannot be a link"), &path));
            }
            if kind.is_dir() {
                if cfg!(feature = "packaged") || !path.join("mod.toml").try_exists()? {
                    continue;
                }
                if name != file {
                    return Err(named(bad("a .mod must be a packed file"), &path));
                }
            } else if !kind.is_file() || file == name {
                continue;
            }
            check_name(name)?;
            if let Some(first) = known.insert(name.to_ascii_lowercase(), path.clone()) {
                return Err(Fault::new(format!(
                    "two installations of `{name}` at {} and {}",
                    first.display(),
                    path.display()
                ))
                .fix("keep only one folder or pack with this name in the two mods directories"));
            }
            found.insert(name.to_owned(), path);
        }
    }
    Ok(found)
}

pub(super) struct Opened {
    #[cfg(not(feature = "packaged"))]
    pub stamps: Option<super::author::Stamps>,
    pub manifest: Manifest,
    pub assets: Assets,
    pub identity: Identity,
}

pub(super) fn open(path: &Path, remaining: &mut usize) -> Result<Opened> {
    #[cfg(not(feature = "packaged"))]
    if plain(path)?.is_dir() {
        let (text, files, stamps) = super::author::cook(path, *remaining)?;
        let manifest = declaration(&text, None)?;
        let mut opened = validated(manifest, files, text.len(), remaining)?;
        opened.stamps = Some(stamps);
        return Ok(opened);
    }
    // Check the small fixed header and all three lengths before allocating even for a sparse file.
    let meta = plain(path)?;
    if !meta.is_file() || meta.len() > (*remaining).min(LIMIT) as u64 {
        return Err(bad("expected a .mod file within the remaining 512 MiB budget"));
    }
    let mut file = File::open(path)?;
    let mut head = [0; HEADER];
    file.read_exact(&mut head).map_err(|_| bad("short AMOD1 header"))?;
    lengths(&head, meta.len())?;
    from_bytes(read_rest(path, file, &head, meta.len() as usize)?, remaining)
}

pub(super) fn from_bytes(mut bytes: Vec<u8>, remaining: &mut usize) -> Result<Opened> {
    let [length, code, _] = lengths(&bytes, bytes.len() as u64)?;
    let manifest = declaration(&bytes[HEADER..HEADER + length], Some(code))?;
    // A files-only choice never hands these bytes to a guest or a compiler.
    let first = HEADER + length + code;
    bytes.drain(..first);
    validated(manifest, bytes, first, remaining)
}

fn validated(manifest: Manifest, bytes: Vec<u8>, other: usize, remaining: &mut usize) -> Result<Opened> {
    let mut allowance = (*remaining).min(LIMIT).checked_sub(other).ok_or_else(|| bad("mod is over budget"))?;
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
    let length = bytes.len();
    let before = allowance;
    let assets = Assets::from_mod_pack(bytes, &mut allowance)?;
    *remaining -= other + length.max(before - allowance);
    Ok(Opened {
        #[cfg(not(feature = "packaged"))]
        stamps: None,
        manifest,
        assets,
        identity,
    })
}

/// Cook a mod folder into an installed pack at the explicit output path. Keep the destination
/// outside both discovery roots while developing, to avoid installing a name twice.
#[cfg(not(feature = "packaged"))]
pub fn pack(folder: &Path, destination: &Path) -> Result<Identity> {
    let (text, files, _) = super::author::cook(folder, LIMIT)?;
    let manifest = declaration(&text, None)?;
    let code = match &manifest.code {
        None => Vec::new(),
        Some(request) => {
            let code = read_file(&folder.join(&request.file), CODE)?;
            if !code.starts_with(b"\0asm\x01\0\0\0") {
                return Err(bad("expected a WebAssembly module").at(&request.file, 0));
            }
            code
        }
    };
    let total = HEADER + text.len() + code.len() + files.len();
    if total > LIMIT {
        return Err(bad("the complete mod exceeds 512 MiB"));
    }
    let mut bytes = Vec::with_capacity(total);
    bytes.extend(MAGIC);
    for n in [text.len(), code.len(), files.len()] {
        bytes.extend((n as u32).to_le_bytes());
    }
    bytes.extend(text);
    bytes.extend(code);
    bytes.extend_from_slice(&files);
    let mut left = LIMIT;
    let other = total - files.len();
    let opened = validated(manifest, files, other, &mut left)?;
    publish(destination, &bytes)?;
    Ok(opened.identity)
}
