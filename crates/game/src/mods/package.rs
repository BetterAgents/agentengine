//! AMOD1, then two little-endian u32 lengths, then mod.toml and an ACP1 file layer. A mod with code is AMOD2 and has
//! three lengths, with that of the Wasm and the Wasm itself in the middle.
//! Discovery reads the declaration alone. Only selection opens the complete file layer.
use super::{Code, Identity, Manifest, bad, named};
use agentengine_assets::{Assets, Font, Kind, Text};
use agentengine_core::{Fault, Result, portable::mod_name};
use agentengine_render::Function;
use agentengine_scene::{Overlay, target};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 5] = b"AMOD1";
const WITH_CODE: &[u8; 5] = b"AMOD2";
/// The sandbox takes no larger module.
pub(super) const CODE: usize = 8 << 20;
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
    if plain(path)?.is_file() && File::open(path)?.read_exact(&mut head).is_ok() && [MAGIC, WITH_CODE].contains(&&head)
    {
        return Ok(());
    }
    Err(Fault::new("something else than a pack is there already")
        .at(path.display().to_string(), 0)
        .fix("name another file"))
}

/// The lengths in the header of a pack, and that of the header.
struct Sizes {
    head: usize,
    text: usize,
    code: usize,
    files: usize,
}

/// As many bytes as the first ones ask for.
fn head(file: &mut File) -> Result<Vec<u8>> {
    let mut head = vec![0; MAGIC.len() + 8];
    file.read_exact(&mut head).map_err(|_| bad("short header of a pack"))?;
    if head.starts_with(WITH_CODE) {
        let mut last = [0; 4];
        file.read_exact(&mut last).map_err(|_| bad("short header of a pack"))?;
        head.extend(last);
    }
    Ok(head)
}

impl Sizes {
    fn read(head: &[u8], total: u64) -> Result<Self> {
        let wrong = || bad("invalid header or section lengths of a pack");
        let (magic, rest) = head.split_at_checked(MAGIC.len()).ok_or_else(wrong)?;
        let mut fields = rest.as_chunks::<4>().0.iter().map(|field| u32::from_le_bytes(*field) as usize);
        let mut next = || fields.next().ok_or_else(wrong);
        let sizes = if magic == WITH_CODE {
            Self { head: 17, text: next()?, code: next()?, files: next()? }
        } else if magic == MAGIC {
            Self { head: 13, text: next()?, code: 0, files: next()? }
        } else {
            return Err(wrong());
        };
        let Self { head, text, code, files } = sizes;
        let is_right = (1..=MANIFEST).contains(&text)
            && code <= CODE
            && files <= LIMIT
            && total <= LIMIT as u64
            && total == (head + text + code + files) as u64;
        if is_right { Ok(sizes) } else { Err(wrong()) }
    }

    fn declaration(&self, bytes: &[u8]) -> Result<Manifest> {
        let manifest = declaration(bytes)?;
        if manifest.code.is_some() != (self.head == 17) {
            return Err(bad("the code in the pack does not agree with its mod.toml"));
        }
        Ok(manifest)
    }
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
        let sizes = Sizes::read(&head(&mut file)?, info.len())?;
        let mut text = vec![0; sizes.text];
        file.read_exact(&mut text).map_err(|_| bad("short mod.toml in pack"))?;
        sizes.declaration(&text)?
    };
    if manifest.name != name {
        return Err(bad(format!("installed as `{name}`, but mod.toml declares `{}`", manifest.name)));
    }
    Ok(manifest)
}

/// The code of a mod alone, for a page that lists it.
pub(super) fn code(path: &Path, code: &Code) -> Result<Wasm> {
    #[cfg(not(feature = "packaged"))]
    if plain(path)?.is_dir() {
        return super::author::code(path, code);
    }
    let _ = code;
    let size = plain(path)?.len();
    let mut file = File::open(path)?;
    let sizes = Sizes::read(&head(&mut file)?, size)?;
    file.seek(SeekFrom::Current(sizes.text as i64))?;
    let mut bytes = vec![0; sizes.code];
    file.read_exact(&mut bytes).map_err(|_| bad("short code in pack"))?;
    Wasm::new(&bytes)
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
    /// Whether it has any files, and they are wanted.
    pub files: bool,
    /// What `[code]` names, read once. Without a usable file the rest of a mod still works.
    pub code: Option<Result<Wasm>>,
    /// What it takes of [`LIMIT`].
    pub bytes: usize,
}

/// The code of a mod as it was read. Whoever checks it and whoever runs it have the same bytes.
#[derive(Clone)]
pub(super) struct Wasm(pub Arc<[u8]>);

impl Wasm {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        if !bytes.starts_with(b"\0asm\x01\0\0\0") {
            return Err(bad("expected a WebAssembly module of version 1"));
        }
        Ok(Self(bytes.into()))
    }
}

/// `root` is the folder of the game, where a development build keeps what it has cooked.
/// Without `files` those of the mod are left out.
pub(super) fn open(path: &Path, root: &Path, wanted: bool) -> Result<Opened> {
    #[cfg(feature = "packaged")]
    let _ = root;
    #[cfg(not(feature = "packaged"))]
    if plain(path)?.is_dir() {
        let (text, files, stamps) = super::author::cook(path, Some(&root.join(".x/mods")))?;
        let manifest = declaration(&text)?;
        let code = manifest.code.as_ref().map(|code| super::author::code(path, code));
        let mut opened = validated(manifest, if wanted { files } else { Assets::pack_empty_mod()? }, text.len())?;
        (opened.stamps, opened.code) = (Some(stamps), code);
        return Ok(opened);
    }
    // Check the small header and all lengths before allocating even for a sparse file.
    let meta = plain(path)?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(bad("expected a .mod file of at most 512 MiB"));
    }
    let mut file = File::open(path)?;
    let head = head(&mut file)?;
    Sizes::read(&head, meta.len())?;
    from_bytes(read_rest(path, file, &head, meta.len() as usize)?, wanted)
}

pub(super) fn from_bytes(mut bytes: Vec<u8>, wanted: bool) -> Result<Opened> {
    let sizes = Sizes::read(&bytes, bytes.len() as u64)?;
    let (text, rest) = bytes[sizes.head..].split_at(sizes.text);
    let manifest = sizes.declaration(text)?;
    let code = manifest.code.is_some().then(|| Wasm::new(&rest[..sizes.code]));
    let first = sizes.head + sizes.text + sizes.code;
    bytes.drain(..first);
    let files = if wanted { bytes } else { Assets::pack_empty_mod()? };
    Ok(Opened { code, ..validated(manifest, files, first)? })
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
        files: !assets.is_empty(),
        assets,
        functions,
        identity,
        code: None,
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
    let code = match &manifest.code {
        Some(code) => Some(super::author::code(folder, code)?.0),
        None => None,
    };
    let sizes: Vec<_> =
        [Some(text.len()), code.as_ref().map(|code| code.len()), Some(files.len())].into_iter().flatten().collect();
    let total = MAGIC.len() + 4 * sizes.len() + sizes.iter().sum::<usize>();
    if total > LIMIT {
        return Err(bad("the complete mod exceeds 512 MiB"));
    }
    let mut bytes = Vec::with_capacity(total);
    bytes.extend(if code.is_some() { WITH_CODE } else { MAGIC });
    for n in sizes {
        bytes.extend((n as u32).to_le_bytes());
    }
    bytes.extend(text);
    bytes.extend_from_slice(code.as_deref().unwrap_or_default());
    bytes.extend_from_slice(&files);
    let other = total - files.len();
    let opened = validated(manifest, files, other)?;
    readable(&opened.assets)?;
    publish(destination, &bytes)?;
    Ok(opened.identity)
}
