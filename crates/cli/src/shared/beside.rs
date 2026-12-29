//! What a program for a Mac needs to have beside itself.
use crate::compile::program_of;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const LIBRARY: &str = "libagentengine_shared.dylib";

/// The libraries that this program looks for beside itself. Empty for one that has the engine inside.
///
/// The one of Rust is put there too if it is missing, since the program would only find it when cargo starts it.
pub fn needs(exe: &Path, root: &Path) -> io::Result<Vec<String>> {
    let all: Vec<String> =
        loads(exe)?.iter().filter_map(|path| path.strip_prefix("@rpath/").map(str::to_owned)).collect();
    if !all.iter().any(|name| name == LIBRARY) {
        return Ok(Vec::new());
    }
    let gone = |name: &&String| *name != LIBRARY && !exe.with_file_name(name).exists();
    if all.iter().any(|name| gone(&name)) {
        let mut rustc = Command::new(program_of("rustc"));
        let out = rustc.args(["--print", "target-libdir"]).current_dir(root).stdin(Stdio::null()).output()?;
        let place = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        for name in all.iter().filter(gone) {
            // Whole or not at all, also when two calls do this at once.
            let next = exe.with_file_name(format!(".{name}-{}", std::process::id()));
            let done = fs::copy(place.join(name), &next).and_then(|_| fs::rename(&next, exe.with_file_name(name)));
            done.map_err(|e| {
                let _ = fs::remove_file(&next);
                io::Error::new(
                    e.kind(),
                    format!("{name} is neither beside the program nor in {}: {e}", place.display()),
                )
            })?;
        }
    }
    Ok(all)
}

/// The paths of the libraries that a program for a Mac names. A file of another kind has none.
fn loads(exe: &Path) -> io::Result<Vec<String>> {
    const MACH_O_64: u32 = 0xfeed_facf;
    /// `LC_LOAD_DYLIB`, for a weak one, and for one that is given on.
    const KINDS: [u32; 3] = [0xc, 0x8000_0018, 0x8000_001f];
    let mut file = File::open(exe)?;
    let mut head = Vec::new();
    file.by_ref().take(32).read_to_end(&mut head)?;
    let number = |bytes: &[u8], at: usize| {
        bytes.get(at..at + 4).map(|four| u32::from_le_bytes(four.try_into().unwrap_or_default()))
    };
    if head.len() < 32 || number(&head, 0) != Some(MACH_O_64) {
        return Ok(Vec::new());
    }
    let mut commands = Vec::new();
    file.take(u64::from(number(&head, 20).unwrap_or(0))).read_to_end(&mut commands)?;
    let (mut rest, mut found) = (&commands[..], Vec::new());
    while let (Some(kind), Some(size)) = (number(rest, 0), number(rest, 4)) {
        let Some(command) = rest.get(..size as usize).filter(|command| command.len() >= 8) else { break };
        if KINDS.contains(&kind)
            && let Some(name) = number(command, 8).and_then(|from| command.get(from as usize..))
        {
            let end = name.iter().position(|byte| *byte == 0).unwrap_or(name.len());
            found.push(String::from_utf8_lossy(&name[..end]).into_owned());
        }
        rest = &rest[size as usize..];
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_names_its_libraries() {
        let own = loads(&std::env::current_exe().unwrap()).unwrap();
        assert!(own.iter().any(|path| path == "/usr/lib/libSystem.B.dylib"), "{own:?}");
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("words"), "no program, but longer than the head of one").unwrap();
        assert!(loads(&folder.path().join("words")).unwrap().is_empty());
        // One that ends in the middle.
        let half = folder.path().join("half");
        fs::write(&half, &fs::read(std::env::current_exe().unwrap()).unwrap()[..200]).unwrap();
        loads(&half).unwrap();
    }
}
