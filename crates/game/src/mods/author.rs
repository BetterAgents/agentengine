//! Only development builds read source folders. Stage just the assets in a fresh directory.
//! In particular a guest workspace, local settings and private keys never reach the cooker.
use super::{
    bad, named,
    package::{self, LIMIT, MANIFEST, plain, read_file},
};
use agentengine_assets::{Assets, Root};
use agentengine_core::Result;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

type Stamp = (Option<SystemTime>, u64);
pub(super) type Stamps = Vec<(PathBuf, Stamp)>;
type Sources = BTreeMap<String, (PathBuf, Stamp)>;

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
            if name.starts_with('.')
                || matches!(
                    lower.as_str(),
                    "src"
                        | "target"
                        | "build"
                        | "keys"
                        | "node_modules"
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
                ) {
                    continue;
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
pub(crate) struct Watch {
    folders: Vec<PathBuf>,
    bases: Vec<PathBuf>,
    last: Result<Stamps>,
}

impl Watch {
    /// The folders were already cooked. Use the stamps taken before each read, including
    /// when an edit lands while a large layer is cooking or the candidate is being checked.
    pub(super) fn new<'a>(sources: impl Iterator<Item = (&'a PathBuf, &'a Stamps)>, bases: Vec<PathBuf>) -> Self {
        let mut folders = Vec::new();
        let mut last = Self::bases(&bases);
        for (folder, stamps) in sources {
            folders.push(folder.clone());
            last.extend_from_slice(stamps);
        }
        Self { folders, bases, last: Ok(last) }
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
            all.push(manifest_stamp(folder)?);
            all.extend(scan(folder)?.into_values());
        }
        Ok(all)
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

fn manifest_stamp(folder: &Path) -> Result<(PathBuf, Stamp)> {
    let path = folder.join("mod.toml");
    let meta = plain(&path)?;
    Ok((path, (meta.modified().ok(), meta.len())))
}

pub(super) fn cook(folder: &Path, remaining: usize) -> Result<(Vec<u8>, Vec<u8>, Stamps)> {
    let meta = plain(folder)?;
    if !meta.is_dir() {
        return Err(bad("expected a mod directory"));
    }
    let mut stamps = vec![manifest_stamp(folder)?];
    let text = read_file(&folder.join("mod.toml"), MANIFEST)?;
    let manifest = package::declaration(&text, None)?;
    if folder.file_name().and_then(|s| s.to_str()) != Some(&manifest.name) {
        return Err(bad(format!("name the mod folder `{}` as in mod.toml", manifest.name)));
    }
    let sources = scan(folder)?;
    let stage = Stage::new()?;
    let (input, output) = (stage.0.join("in"), stage.0.join("out"));
    fs::create_dir(&input)?;
    let mut left = remaining.min(LIMIT).checked_sub(text.len()).ok_or_else(|| bad("mod exceeds 512 MiB"))?;
    let mut expanded = left;
    let mut names = std::collections::BTreeSet::new();
    for (name, (file, _)) in &sources {
        if !names.insert(name.to_lowercase()) {
            return Err(bad("two source names differ only in case").at(name, 0));
        }
        let bytes = read_file(file, left)?;
        left -= bytes.len();
        let companion = |path: &str| {
            let (file, _) = sources.get(path)?;
            read_file(file, LIMIT).ok()
        };
        let cost = Assets::mod_source_size(name, &bytes, companion).map_err(|fault| fault.at(name, 0))?;
        expanded = expanded.checked_sub(cost).ok_or_else(|| bad("expanded mod assets exceed 512 MiB").at(name, 0))?;
        let to = input.join(name);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(to, bytes)?;
    }
    // Use identical compression settings for editing and packing so an unchanged layer keeps its identity.
    let report = agentengine_assets::cook(&[Root::new("", &input)], &output)?;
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
