//! Project shaders override the library from the same relative paths in a player build.
//! Check the include tree before touching the last export. Never traverse a link into other files.
use crate::functions::Functions;
use agentengine_core::{Fault, Result};
use agentengine_sim::StateHash;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

const MARK: &str = ".agentengine";
const MADE: &str = "Generated shader directory. Edit the original shaders and export again.\n";

fn fault(file: &Path, cause: impl ToString) -> Fault {
    Fault::new(cause.to_string())
        .at(file.display().to_string(), 0)
        .fix("keep shaders and their includes as regular files under the project's shaders folder")
}

/// Find the shader entries and their notices, including files that replace only part of the library.
fn sources(root: &Path, folder: &Path, files: &mut BTreeSet<PathBuf>, entries: &mut Vec<PathBuf>) -> Result<()> {
    let here = root.join(folder);
    let read = fs::read_dir(&here).map_err(|e| fault(&here, e))?;
    for entry in read {
        let entry = entry.map_err(|e| fault(&here, e))?;
        let kind = entry.file_type().map_err(|e| fault(&entry.path(), e))?;
        let name = folder.join(entry.file_name());
        if kind.is_symlink() {
            return Err(fault(&entry.path(), "a shader path is a link"));
        } else if kind.is_dir() {
            sources(root, &name, files, entries)?;
        } else if kind.is_file() {
            let stem = name.file_stem().unwrap_or_default().to_string_lossy();
            if name.extension().is_some_and(|ext| ext == "wgsl") {
                entries.push(name);
            } else if ["LICENSE", "LICENCE", "NOTICE", "COPYING"].iter().any(|n| stem.split('-').next() == Some(*n)) {
                files.insert(name);
            }
        }
    }
    Ok(())
}

fn relative(file: &Path, include: &str) -> Option<PathBuf> {
    let mut path = file.parent()?.to_owned();
    for part in Path::new(include).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => return None,
        }
    }
    (!path.as_os_str().is_empty() && path != Path::new(MARK)).then_some(path)
}

fn collect(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut files = BTreeSet::new();
    if !root.is_symlink() && !root.try_exists()? {
        return Ok(files);
    }
    if root.is_symlink() || !root.is_dir() {
        return Err(fault(root, "expected a shader folder"));
    }
    let mut entries = Vec::new();
    sources(root, Path::new(""), &mut files, &mut entries)?;
    // Includes can have another extension. Check paths before the GPU reader expands any of them.
    let mut pending = entries.clone();
    while let Some(name) = pending.pop() {
        let path = root.join(&name);
        if !files.insert(name.clone()) {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|e| fault(&path, e))?;
        for (index, line) in text.lines().enumerate() {
            let Some(include) = agentengine_gpu::included_shader(line) else { continue };
            let Some(child) = relative(&name, include) else {
                return Err(fault(&path, format!("cannot export include {include:?}"))
                    .at(path.display().to_string(), index as u32 + 1));
            };
            // A missing file may come from the built-in library. The check below resolves it.
            if root.join(&child).is_file() {
                pending.push(child);
            }
        }
    }
    for entry in entries {
        let shader = root.join(entry);
        // Includes can be incomplete WGSL. A named entry with its own pass must stand on its own.
        if fs::read_to_string(&shader)?.lines().any(|line| line.trim_start().starts_with("//! pass=")) {
            agentengine_gpu::compose(&shader)?;
        } else {
            agentengine_gpu::unchecked(&shader)?;
        }
    }
    Ok(files)
}

fn occupied(path: &Path) -> Fault {
    Fault::new("this shader folder belongs to the project or has changed since export")
        .at(path.display().to_string(), 0)
        .fix("keep the edits and export to a new folder such as dist-new")
}

/// Only replace the directory we wrote, including its notices. A new untracked file or an
/// edit to a player's copy is worth keeping even if the original directory marker survives.
fn stamp(root: &Path) -> Result<String> {
    fn visit(root: &Path, here: &Path, hash: &mut StateHash) -> Result<()> {
        let mut names = fs::read_dir(here)?.collect::<std::io::Result<Vec<_>>>()?;
        names.sort_unstable_by_key(|entry| entry.file_name());
        for entry in names {
            let file = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() || !(kind.is_file() || kind.is_dir()) {
                return Err(occupied(&file));
            }
            if file == root.join(MARK) {
                continue;
            }
            hash.bytes(entry.file_name().as_encoded_bytes());
            hash.word(u64::from(kind.is_dir()));
            if kind.is_dir() {
                visit(root, &file, hash)?;
            } else {
                hash.bytes(&fs::read(file)?);
            }
        }
        hash.word(0);
        Ok(())
    }
    let mut hash = StateHash::new();
    visit(root, root, &mut hash)?;
    Ok(format!("{MADE}{:016x}\n", hash.finish()))
}

pub(super) fn copy(folder: &Path, out: &Path) -> Result<usize> {
    let from = folder.join("shaders");
    let to = out.join("shaders");
    if to.is_symlink() || (from.try_exists()? && out.canonicalize()?.starts_with(from.canonicalize()?)) {
        return Err(occupied(&to));
    }
    let files = collect(&from)?;
    // A player would see the plain color, and nobody would tell.
    if let Some(fault) = Functions::read(folder, None).mistakes().next() {
        return Err(fault.clone());
    }
    let replace = to.try_exists()?;
    if replace {
        let mark = to.join(MARK);
        if !to.is_dir()
            || mark.is_symlink()
            || !mark.is_file()
            || (from.is_dir() && from.canonicalize()?.starts_with(to.canonicalize()?))
            || fs::read_to_string(mark)? != stamp(&to)?
        {
            return Err(occupied(&to));
        }
    } else if files.is_empty() {
        return Ok(0);
    }
    // Stage the full set beside its destination. A copy error must not leave a mix of
    // include files from different builds. Only remove a backup after the swap succeeds.
    let work = out.join(format!(".shader-export-{}", std::process::id()));
    fs::create_dir(&work).map_err(|e| {
        Fault::new(e.to_string())
            .at(work.display().to_string(), 0)
            .fix("export to a fresh folder with room for the shaders")
    })?;
    let old = work.join("previous");
    let new = work.join("next");
    let update = || -> Result<()> {
        if !files.is_empty() {
            fs::create_dir(&new)?;
            for name in &files {
                let dest = new.join(name);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(from.join(name), &dest).map_err(|e| fault(&dest, e))?;
            }
            fs::write(new.join(MARK), stamp(&new)?)?;
        }
        if replace {
            fs::rename(&to, &old)?;
        }
        if !files.is_empty()
            && let Err(e) = fs::rename(&new, &to)
        {
            if replace && fs::rename(&old, &to).is_err() {
                return Err(Fault::new(e.to_string())
                    .at(old.display().to_string(), 0)
                    .fix("the previous shaders are here. Move them back and export to a fresh folder"));
            }
            return Err(e.into());
        }
        Ok(())
    };
    let result = update();
    if result.is_ok() || matches!(old.try_exists(), Ok(false)) {
        fs::remove_dir_all(work)?;
    }
    result?;
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_gets_the_same_shaders_with_local_and_library_includes() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let game = folder.path();
        let out = game.join("dist");
        fs::create_dir(&out)?;
        assert_eq!(copy(game, &out)?, 0);
        let from = game.join("shaders");
        let to = out.join("shaders");
        fs::create_dir_all(from.join("include"))?;
        fs::write(from.join("leaf.wgsl"), "#include \"include/leaf.wgsl\"\n#include \"include/tone.wgsl\"\n")?;
        fs::write(from.join("include/leaf.wgsl"), "#include \"../value.inc\"\n")?;
        fs::write(from.join("value.inc"), "const SCALE = 5.;\n")?;
        fs::write(from.join("LICENSE-MIT"), "notice")?;
        fs::write(from.join("notes.txt"), "not for the player")?;
        assert_eq!(copy(game, &out)?, 4);
        assert_eq!(
            agentengine_gpu::unchecked(to.join("leaf.wgsl"))?,
            agentengine_gpu::unchecked(from.join("leaf.wgsl"))?
        );
        assert!(to.join("LICENSE-MIT").exists());
        assert!(!to.join("notes.txt").exists());
        assert!(!to.join("include/tone.wgsl").exists());
        fs::write(from.join("leaf.wgsl"), "#include \"../out.wgsl\"")?;
        assert_eq!(copy(game, &out).unwrap_err().line, 1);
        fs::write(from.join("leaf.wgsl"), "#include \"absent.wgsl\"")?;
        assert!(copy(game, &out).is_err());
        assert!(to.join("leaf.wgsl").exists());
        fs::remove_file(from.join("leaf.wgsl"))?;
        assert_eq!(copy(game, &out)?, 3);
        assert!(!to.join("leaf.wgsl").exists());
        fs::remove_dir_all(from)?;
        assert_eq!(copy(game, &out)?, 0);
        assert!(!to.exists());
        Ok(())
    }

    #[test]
    fn a_local_change_in_the_export_is_not_lost() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let game = folder.path();
        let out = game.join("dist");
        let name = "shaders/plant.wgsl";
        fs::create_dir(game.join("shaders"))?;
        fs::create_dir(&out)?;
        fs::write(game.join(name), "const COLOR = 1.;")?;
        assert_eq!(copy(game, &out)?, 1);
        fs::write(out.join(name), "local")?;
        assert!(copy(game, &out).is_err());
        assert_eq!(fs::read_to_string(out.join(name))?, "local");
        fs::copy(game.join(name), out.join(name))?;
        let note = out.join("shaders/notes");
        fs::write(&note, "unrelated")?;
        assert!(copy(game, &out).is_err());
        assert_eq!(fs::read_to_string(&note)?, "unrelated");
        fs::remove_file(note)?;
        fs::write(game.join(name), "//! pass=opaque\ninvalid wgsl")?;
        assert!(copy(game, &out).is_err());
        assert_eq!(fs::read_to_string(out.join(name))?, "const COLOR = 1.;");
        Ok(())
    }

    #[test]
    fn a_surface_function_reaches_the_player_and_a_broken_one_stops_the_export() -> Result<()> {
        const GOOD: &str = "fn surface(at: Point) -> Look { return plain(at); }";
        let folder = tempfile::tempdir()?;
        let game = folder.path();
        let out = game.join("dist");
        fs::create_dir(game.join("shaders"))?;
        fs::create_dir(&out)?;
        let write = |name: &str, text: &str| fs::write(game.join(format!("shaders/{name}.wgsl")), text);
        let kept = || fs::read_to_string(out.join("shaders/lava.wgsl"));
        write("lava", GOOD)?;
        // What a whole shader includes is no function, whatever it is called there.
        write("whole", "#include \"tone.wgsl\"\n")?;
        write("tone", "fn surface(x: f32) -> f32 { return x; }")?;
        write("mix", "fn surface_mix(x: f32) -> f32 { return x; }")?;
        assert_eq!(copy(game, &out)?, 4);
        // A program for players has its files in this folder, and looks for functions as any game does.
        let origin = crate::library::Origin::Cooked(None);
        let player = crate::library::Library::from_origin(out.clone(), origin);
        assert!(player.functions().get("lava").is_some());

        write("lava", "fn surface(at: Point) -> Look {\n    return plane(at);\n}")?;
        let fault = copy(game, &out).unwrap_err();
        assert_eq!((fault.file.as_str(), fault.line), ("shaders/lava.wgsl", 2), "{fault}");
        assert!(fault.fix.contains("did you mean `plain`?"), "{fault}");
        assert_eq!(kept()?, GOOD);

        write("lava", &format!("// New.\n{GOOD}"))?;
        for i in 1..=16 {
            write(&format!("own{i:02}"), GOOD)?;
        }
        let fault = copy(game, &out).unwrap_err();
        assert!(fault.file == "shaders/own16.wgsl" && fault.cause.contains("at most 16"), "{fault}");
        assert_eq!(kept()?, GOOD);
        fs::remove_file(game.join("shaders/own16.wgsl"))?;
        assert_eq!(copy(game, &out)?, 19);
        Ok(())
    }

    #[test]
    fn a_folder_not_made_by_export_stays() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let game = folder.path();
        let out = game.join("dist");
        fs::create_dir_all(out.join("shaders"))?;
        let file = out.join("shaders/keep.wgsl");
        fs::write(&file, "mine")?;
        assert!(copy(game, &out).is_err());
        assert_eq!(fs::read_to_string(file)?, "mine");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(out.join("shaders"), game.join("shaders"))?;
            assert!(collect(&game.join("shaders")).is_err());
        }
        Ok(())
    }
}
