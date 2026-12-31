//! Only development builds start with source folders. A program for players reads one when it is asked to pack it.
//! Stage just the assets in a fresh directory. In particular source trees, local settings and private keys never
//! reach the cooker.
use super::{
    bad,
    manifest::Code,
    named,
    package::{self, CODE, LIMIT, MANIFEST, Wasm, plain, read_file},
};
use agentengine_assets::Assets;
use agentengine_core::{Fault, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

type Stamp = (Option<SystemTime>, u64);
pub(super) type Stamps = Vec<(PathBuf, Stamp)>;
type Sources = BTreeMap<String, (PathBuf, Stamp)>;

/// What to use for a format that people try and the engine does not read.
fn instead(ending: &str) -> Option<&'static [&'static str]> {
    match ending {
        "mp3" | "m4a" | "aac" | "flac" | "opus" | "wma" | "aif" | "aiff" => Some(&["ogg", "wav"]),
        "fbx" | "obj" | "blend" | "dae" | "stl" => Some(&["glb", "gltf"]),
        "gif" | "bmp" | "tga" | "tif" | "tiff" => Some(&["png", "webp"]),
        _ => None,
    }
}

/// A warning for each format of files that are left out, but for those that have the one made from them beside them.
pub(super) fn unread<'a>(folder: &Path, files: impl Iterator<Item = &'a PathBuf>) -> Vec<Fault> {
    let mut all = BTreeMap::<String, (Vec<&Path>, &[&str])>::new();
    for path in files {
        let ending = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let Some(other) = instead(&ending) else { continue };
        if !other.iter().any(|ending| path.with_extension(ending).exists()) {
            all.entry(ending).or_insert((Vec::new(), other)).0.push(path);
        }
    }
    let told = |(files, other): (Vec<&Path>, &[&str])| {
        let name = files[0].strip_prefix(folder).unwrap_or(files[0]).display().to_string();
        let without =
            if files.len() == 1 { "the file".into() } else { format!("this file and {} more", files.len() - 1) };
        let cause = format!("warning: the engine does not read this format, so the mod goes on without {without}");
        Fault::new(cause).at(name, 0).fix(format!("convert it to .{}", other.join(" or .")))
    };
    all.into_values().map(told).collect()
}

/// Whether the engine reads a file of this name, and does not only know what to use instead.
fn is_read(name: &str) -> bool {
    instead(&name.rsplit('.').next().unwrap_or("").to_ascii_lowercase()).is_none()
}

/// The files that a pack of this folder has, but for mod.toml.
pub(super) fn names(folder: &Path) -> Result<Vec<String>> {
    Ok(scan(folder)?.into_keys().filter(|name| is_read(name)).collect())
}

fn scan(folder: &Path) -> Result<Sources> {
    fn visit(
        directory: &Path,
        prefix: &str,
        inside: bool,
        files: &mut Sources,
        location: &mut Option<bool>,
    ) -> Result<()> {
        for item in fs::read_dir(directory)? {
            let item = item?;
            let path = item.path();
            let name = item.file_name().into_string().map_err(|_| bad("mod file names must be UTF-8"))?;
            let lower = name.to_ascii_lowercase();
            // Deeper down these are folders like any other.
            let is_work = prefix.is_empty() && !inside && matches!(lower.as_str(), "src" | "target" | "build" | "keys");
            if name.starts_with('.')
                || is_work
                || matches!(
                    lower.as_str(),
                    "node_modules"
                        | "mod.toml"
                        | "cargo.toml"
                        | "cargo.lock"
                        | "rust-toolchain.toml"
                        | "mod-api.json"
                        | "manifest.json"
                        | "package.json"
                )
            {
                continue;
            }
            let meta = plain(&path)?;
            if meta.is_dir() && prefix.is_empty() && !inside && name == "assets" {
                visit(&path, "", true, files, location)?;
                continue;
            }
            let relative = format!("{prefix}{name}");
            if !meta.is_dir() {
                let ending = lower.rsplit('.').next().unwrap_or("");
                if matches!(ending, "wasm" | "pem" | "key") {
                    continue;
                }
                Assets::check_mod_path(&relative)?;
                if !matches!(
                    ending,
                    "toml"
                        | "json"
                        | "tmj"
                        | "tsj"
                        | "csv"
                        | "txt"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "dds"
                        | "wav"
                        | "qoa"
                        | "ogg"
                        | "glb"
                        | "gltf"
                        | "bin"
                        | "npy"
                        | "cube"
                        | "ttf"
                        | "otf"
                        | "wgsl"
                ) {
                    if instead(ending).is_some() {
                        files.insert(relative, (path, (meta.modified().ok(), meta.len())));
                    }
                    continue;
                }
                if !relative.ends_with(ending) {
                    let fault = bad(format!("the ending of this file is not `.{ending}` in small letters"));
                    return Err(fault.fix("write the ending in small letters").at(relative, 0));
                }
                if location.is_some_and(|old| old != inside) {
                    return Err(
                        bad("mixing files below assets/ with files at the mod root is ambiguous").at(relative, 0)
                    );
                }
                *location = Some(inside);
                if files.len() >= 32_768 {
                    return Err(bad("a mod can hold at most 32768 sources"));
                }
                files.insert(relative, (path, (meta.modified().ok(), meta.len())));
            } else {
                Assets::check_mod_path(&relative)?;
                visit(&path, &format!("{relative}/"), inside, files, location)?;
            }
        }
        Ok(())
    }

    if !plain(folder)?.is_dir() {
        return Err(named(bad("expected a mod folder"), folder));
    }
    let mut files = Sources::new();
    visit(folder, "", false, &mut files, &mut None)?;
    Ok(files)
}

/// Poll at the same cadence as the game's own text files. A failed scan is a change too.
#[cfg(not(feature = "packaged"))]
pub(crate) struct Watch {
    folders: Vec<PathBuf>,
    bases: Vec<PathBuf>,
    last: Result<Stamps>,
    /// The code of mods in folders, apart from the files: a new one changes nothing that the game has read.
    code: Vec<PathBuf>,
    /// `None` until the first look, which comes after they were read.
    built: Option<Stamps>,
}

#[cfg(not(feature = "packaged"))]
impl Watch {
    /// The folders were already cooked. Use the stamps taken before each read, including
    /// when an edit lands while a large layer is cooking or the candidate is being checked.
    pub(super) fn new<'a>(
        sources: impl Iterator<Item = (&'a PathBuf, &'a Stamps)>,
        bases: Vec<PathBuf>,
        code: Vec<PathBuf>,
    ) -> Self {
        let mut folders = Vec::new();
        let mut last = Self::bases(&bases);
        for (folder, stamps) in sources {
            folders.push(folder.clone());
            last.extend_from_slice(stamps);
        }
        Self { folders, bases, last: Ok(last), code, built: None }
    }

    fn bases(paths: &[PathBuf]) -> Stamps {
        paths
            .iter()
            .filter_map(|path| {
                let meta = fs::metadata(path).ok()?;
                Some((path.clone(), (meta.modified().ok(), meta.len())))
            })
            .collect()
    }

    fn stamps(&self) -> Result<Stamps> {
        let mut all = Self::bases(&self.bases);
        for folder in &self.folders {
            all.append(&mut stamps(folder)?);
        }
        Ok(all)
    }

    /// Whether a tool has built the code of a mod anew.
    pub(crate) fn code_changed(&mut self) -> bool {
        if self.code.is_empty() {
            return false;
        }
        let now = Some(Self::bases(&self.code));
        let changed = now != self.built;
        self.built = now;
        changed
    }

    pub(crate) fn changed(&mut self) -> bool {
        let now = self.stamps();
        if now == self.last {
            return false;
        }
        self.last = now;
        true
    }
}

struct Stage(PathBuf);

impl Stage {
    fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("agentengine-mod-{}-{id}", std::process::id()));
        fs::create_dir(&path).map_err(|e| named(e.into(), &path))?;
        Ok(Self(path))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Until the result is dropped nobody else cooks this mod, in this program or another one. What is packed then is what
/// was cooked, and the stamps are those of its sources.
pub(super) fn lock(output: &Path) -> Result<fs::File> {
    fs::create_dir_all(output)?;
    let path = output.join("pack.lock");
    let file = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path);
    file.and_then(|file| file.lock().map(|()| file)).map_err(|e| named(e.into(), &path))
}

fn manifest_stamp(folder: &Path) -> Result<(PathBuf, Stamp)> {
    let path = folder.join("mod.toml");
    let meta = plain(&path)?;
    Ok((path, (meta.modified().ok(), meta.len())))
}

/// How the files of a mod are now, as [`cook`] has seen them.
pub(super) fn stamps(folder: &Path) -> Result<Stamps> {
    let mut all = vec![manifest_stamp(folder)?];
    all.extend(scan(folder)?.into_values());
    Ok(all)
}

/// What a tool has built from the sources of the mod.
pub(super) fn code(folder: &Path, code: &Code) -> Result<Wasm> {
    let path = folder.join(&code.file);
    read_file(&path, CODE).and_then(|bytes| Wasm::new(&bytes)).map_err(|fault| {
        let fix = "build the mod for `wasm32-unknown-unknown` and put the file beside mod.toml";
        named(fault.fix(fix), &path)
    })
}

/// `kept` is a folder for the cooked files of all mods. Then the next edit only cooks what is new, and pictures with the
/// effort for edits. Without it everything is made as for players.
pub(super) fn cook(folder: &Path, kept: Option<&Path>) -> Result<(Vec<u8>, Vec<u8>, Stamps)> {
    let meta = plain(folder)?;
    if !meta.is_dir() {
        return Err(bad("expected a mod directory"));
    }
    let kept = kept.zip(folder.file_name()).map(|(kept, name)| kept.join(name));
    let _lock = kept.as_deref().map(lock).transpose()?;
    let mut stamps = vec![manifest_stamp(folder)?];
    let text = read_file(&folder.join("mod.toml"), MANIFEST)?;
    let manifest = package::declaration(&text)?;
    if folder.file_name().and_then(|s| s.to_str()) != Some(&manifest.name) {
        return Err(bad(format!("name the mod folder `{}` as in mod.toml", manifest.name)));
    }
    let sources = scan(folder)?;
    let stage = Stage::new()?;
    let input = stage.0.join("in");
    let output = kept.clone().unwrap_or_else(|| stage.0.join("out"));
    fs::create_dir(&input)?;
    let mut names = std::collections::BTreeSet::new();
    for (name, (file, _)) in &sources {
        if !is_read(name) {
            continue;
        }
        if !names.insert(name.to_lowercase()) {
            return Err(bad("two source names differ only in case").at(name, 0));
        }
        let bytes = read_file(file, LIMIT)?;
        let companion = |path: &str| {
            let (file, _) = sources.get(path)?;
            read_file(file, LIMIT).ok()
        };
        // Each alone, so that the cook stays small. What all of them take is counted when their pack is opened: a picture
        // is much smaller there than here.
        if Assets::mod_source_size(name, &bytes, companion).map_err(|fault| fault.at(name, 0))? > LIMIT {
            return Err(bad("one file of a mod takes more than 512 MiB when it is unpacked").at(name, 0));
        }
        let to = input.join(name);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(to, bytes)?;
    }
    let report = agentengine_assets::cook_mod(&input, &output, kept.is_some())?;
    if let Some(mut fault) = report.faults.into_iter().next() {
        if let Ok(relative) = Path::new(&fault.file).strip_prefix(&input) {
            fault.file = relative.display().to_string();
        }
        return Err(fault);
    }
    let files = Assets::pack_mod(&output)?;
    stamps.extend(sources.into_values());
    Ok((text, files, stamps))
}
