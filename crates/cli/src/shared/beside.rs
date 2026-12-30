//! What a program for a Mac needs to have beside itself.
use crate::compile::program_of;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const LIBRARY: &str = "libagentengine_shared.dylib";

/// Whether this is the engine or the library of Rust that belongs to it.
pub fn is_ours(name: &str) -> bool {
    name == LIBRARY || name.starts_with("libstd-") && name.ends_with(".dylib")
}

/// Do this again for a moment while another build puts its files in place.
pub fn patient<T>(mut work: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let began = Instant::now();
    loop {
        match work() {
            Err(e)
                if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ResourceBusy)
                    && began.elapsed() < Duration::from_millis(500) =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            done => return done,
        }
    }
}

/// The libraries of ours that this program looks for beside itself. Empty for one that has the engine inside.
///
/// It finds those of others as it does without us, by what the game has told the linker. A copy would soon be old.
///
/// The one of Rust is put there too if it is missing, since the program would only find it when cargo starts it.
pub fn needs(exe: &Path, root: &Path) -> io::Result<Vec<String>> {
    let all = loads(exe)?;
    let all = all.iter().filter_map(|path| path.strip_prefix("@rpath/")).filter(|name| is_ours(name));
    let all: Vec<String> = all.map(str::to_owned).collect();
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

/// The number of the build of the engine that this program or library is from, see `crates/shared`. Only the head of
/// the file is read for it, and nothing else can be taken for it.
pub fn stamp(file: &Path) -> io::Result<Option<u128>> {
    /// `LC_SEGMENT_64`, which lists sections of 80 bytes after its own 72.
    const SEGMENT: u32 = 0x19;
    const NAME: &[u8] = b"__agentengine\0\0\0__TEXT\0";
    let mut file = File::open(file)?;
    for (kind, command) in commands(&mut file)? {
        let sections = command.get(72..).filter(|_| kind == SEGMENT).unwrap_or_default();
        let Some(section) = sections.chunks_exact(80).find(|section| section.starts_with(NAME)) else { continue };
        let mut own = [0; 16];
        file.seek(SeekFrom::Start(u64::from(number(section, 48).unwrap_or(0))))?;
        file.read_exact(&mut own)?;
        return Ok(Some(u128::from_le_bytes(own)));
    }
    Ok(None)
}

/// Whether all is there that the head speaks of. Where the disk cannot clone, cargo fills the file for a while, and the
/// number at its begin is right long before its end is.
pub fn is_whole(file: &Path) -> io::Result<bool> {
    const SEGMENT: u32 = 0x19;
    let mut file = File::open(file)?;
    let size = file.metadata()?.len();
    let long = |command: &[u8], at: usize| {
        command.get(at..at + 8).map_or(0, |eight| u64::from_le_bytes(eight.try_into().unwrap_or_default()))
    };
    let all = commands(&mut file)?;
    let mut segments = all.iter().filter(|(kind, _)| *kind == SEGMENT);
    Ok(segments.all(|(_, command)| long(command, 40).saturating_add(long(command, 48)) <= size))
}

/// The paths of the libraries that a program for a Mac names. A file of another kind has none.
fn loads(exe: &Path) -> io::Result<Vec<String>> {
    /// `LC_LOAD_DYLIB`, for a weak one, and for one that is given on.
    const KINDS: [u32; 3] = [0xc, 0x8000_0018, 0x8000_001f];
    let commands = commands(&mut File::open(exe)?)?;
    let names = commands.iter().filter(|(kind, _)| KINDS.contains(kind)).filter_map(|(_, command)| {
        let name = command.get(number(command, 8)? as usize..)?;
        let end = name.iter().position(|byte| *byte == 0).unwrap_or(name.len());
        Some(String::from_utf8_lossy(&name[..end]).into_owned())
    });
    Ok(names.collect())
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|four| u32::from_le_bytes(four.try_into().unwrap_or_default()))
}

/// What the head of a program or library tells macOS, each with its kind. A file of another kind has nothing.
fn commands(file: &mut File) -> io::Result<Vec<(u32, Vec<u8>)>> {
    const MACH_O_64: u32 = 0xfeed_facf;
    let mut head = Vec::new();
    file.by_ref().take(32).read_to_end(&mut head)?;
    if head.len() < 32 || number(&head, 0) != Some(MACH_O_64) {
        return Ok(Vec::new());
    }
    let mut all = Vec::new();
    file.take(u64::from(number(&head, 20).unwrap_or(0))).read_to_end(&mut all)?;
    let (mut rest, mut found) = (&all[..], Vec::new());
    while let (Some(kind), Some(size)) = (number(rest, 0), number(rest, 4)) {
        let Some(command) = rest.get(..size as usize).filter(|command| command.len() >= 8) else { break };
        found.push((kind, command.to_vec()));
        rest = &rest[size as usize..];
    }
    Ok(found)
}

/// A small file with the head of a program that names these libraries, the number of its engine, and `more` at the end.
#[cfg(test)]
pub fn small(names: &[&str], stamp: Option<u128>, more: &str) -> Vec<u8> {
    let command = |kind: u32, mut rest: Vec<u8>| {
        rest.resize(rest.len().next_multiple_of(8), 0);
        [kind.to_le_bytes().to_vec(), (rest.len() as u32 + 8).to_le_bytes().to_vec(), rest].concat()
    };
    let mut all: Vec<u8> = names
        .iter()
        .flat_map(|name| {
            command(0xc, [&24_u32.to_le_bytes()[..], &[0; 12], format!("@rpath/{name}\0").as_bytes()].concat())
        })
        .collect();
    if stamp.is_some() {
        // One section, and its content right after the head.
        let (mut segment, at) = (vec![0; 64 + 80], 32 + all.len() as u32 + 72 + 80);
        segment[64..87].copy_from_slice(b"__agentengine\0\0\0__TEXT\0");
        segment[112..116].copy_from_slice(&at.to_le_bytes());
        all.extend(command(0x19, segment));
    }
    let numbers = [0xfeed_facf_u32, 0, 0, 2, names.len() as u32 + u32::from(stamp.is_some()), all.len() as u32, 0, 0];
    let head = numbers.iter().flat_map(|number| number.to_le_bytes());
    let stamp = stamp.map(u128::to_le_bytes);
    head.chain(all).chain(stamp.into_iter().flatten()).chain(more.bytes()).collect()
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
        assert_eq!(stamp(&folder.path().join("words")).unwrap(), None);
        // One that ends in the middle.
        let half = folder.path().join("half");
        fs::write(&half, &fs::read(std::env::current_exe().unwrap()).unwrap()[..200]).unwrap();
        loads(&half).unwrap();
        stamp(&half).unwrap();
        let whole = fs::read(std::env::current_exe().unwrap()).unwrap();
        fs::write(&half, &whole[..whole.len() / 2]).unwrap();
        assert!(!is_whole(&half).unwrap() && is_whole(&std::env::current_exe().unwrap()).unwrap());
    }

    #[test]
    fn only_our_libraries_are_needed_and_the_number_is_that_of_the_section() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("ship");
        let rust = "libstd-12.dylib";
        fs::write(folder.path().join(rust), "").unwrap();
        // The name of the section somewhere else in the file is only text.
        fs::write(&file, small(&["libhull.dylib", LIBRARY, rust], Some(7 << 90), "__agentengine")).unwrap();
        assert_eq!(needs(&file, folder.path()).unwrap(), [LIBRARY, rust]);
        assert_eq!(stamp(&file).unwrap(), Some(7 << 90));
        fs::write(&file, small(&["libhull.dylib"], None, "__agentengine\0\0\0__TEXT\0")).unwrap();
        assert!(needs(&file, folder.path()).unwrap().is_empty());
        assert_eq!(stamp(&file).unwrap(), None);
    }
}
