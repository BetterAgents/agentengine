//! An application for the Mac: a folder that looks like one file, and opens by a double click.
use super::{Plan, fresh, icon};
use agentengine_core::{Fault, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Whether this game can open a microphone.
const VOICE: bool = cfg!(all(feature = "voice", feature = "p2p"));
const MICROPHONE: &str = "com.apple.security.device.audio-input";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
                    \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n";
const TAIL: &str = "</dict>\n</plist>\n";

/// Where the parts of it are.
pub struct Bundle {
    pub folder: PathBuf,
    contents: PathBuf,
}

impl Bundle {
    pub fn new(out: &Path, title: &str) -> Result<Self> {
        // A colon is a slash there, and a dot in front hides a file.
        let name: String = title.chars().map(|c| if "/:\\".contains(c) || c.is_control() { '-' } else { c }).collect();
        let folder = out.join(format!("{}.app", name.trim().trim_start_matches('.')));
        let contents = folder.join("Contents");
        for part in ["MacOS", "Resources"] {
            std::fs::create_dir_all(contents.join(part))?;
        }
        Ok(Self { folder, contents })
    }
    /// The program looks for its files here, see [`Args::folder`](crate::Args).
    pub fn files(&self) -> PathBuf {
        self.contents.join("Resources")
    }

    /// Everything but the files of the game.
    pub fn finish(&self, plan: &Plan, program: &Path) -> Result<()> {
        whole(program)?;
        let name = program.file_name().unwrap_or_default();
        fresh(program, &self.contents.join("MacOS").join(name))?;
        std::fs::write(self.files().join("icon.icns"), icon::icns(&plan.icon)?)?;
        std::fs::write(self.contents.join("Info.plist"), list(plan, &name.to_string_lossy()))?;
        // The linker has signed the program for this Mac, but not what lies around it. Without a seal around all of it
        // a copy on another Mac counts as damaged.
        let mut codesign = Command::new("codesign");
        codesign.args(["--force", "--sign", "-"]);
        // With the hardened runtime the system ends a program that asks for the microphone without this right. Whoever
        // signs the application again keeps it with `--preserve-metadata=entitlements`.
        let rights = if VOICE { Some(Rights::new()?) } else { None };
        if let Some(Rights(file)) = &rights {
            codesign.arg("--entitlements").arg(file);
        }
        let seal = codesign.arg(&self.folder).stdin(Stdio::null()).output().map_err(|e| {
            Fault::new(format!("codesign does not start: {e}")).fix("it is a part of macOS: look at PATH")
        })?;
        if !seal.status.success() {
            let cause = String::from_utf8_lossy(&seal.stderr).trim().to_owned();
            return Err(Fault::new(format!("codesign: {cause}")).fix(format!("remove {}", self.folder.display())));
        }
        Ok(())
    }
}

/// Refuse a program that looks for the engine in a library, see `crates/shared`. Players would not have it.
fn whole(program: &Path) -> Result<()> {
    let mut file = std::fs::File::open(program)?;
    // The head tells its own length after 20 bytes, and names all libraries.
    let mut head = Vec::new();
    file.by_ref().take(32).read_to_end(&mut head)?;
    let length = head.get(20..24).map_or(0, |size| u32::from_le_bytes(size.try_into().unwrap_or_default()));
    file.take(length.into()).read_to_end(&mut head)?;
    let name = b"@rpath/libagentengine_shared.dylib";
    if head.windows(name.len()).any(|part| part == name) {
        return Err(Fault::new("the program for players has the engine in a library, and nobody but you has that one")
            .fix("take `shared` out of what `packaged` switches on, under [features] in Cargo.toml"));
    }
    Ok(())
}

/// What the seal shall allow, for codesign to read. The file has a name of its own, away from those of the user, and
/// goes away with this.
struct Rights(PathBuf);

impl Rights {
    fn new() -> Result<Self> {
        Self::with(|mut file| file.write_all(format!("{HEAD}\t<key>{MICROPHONE}</key>\n\t<true/>\n{TAIL}").as_bytes()))
    }

    fn with(write: impl Fn(std::fs::File) -> std::io::Result<()>) -> Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let name = format!("agentengine-{}-{}.entitlements", std::process::id(), NEXT.fetch_add(1, Relaxed));
            let path = std::env::temp_dir().join(name);
            let fault = |e| {
                Fault::new(format!("cannot write {}: {e}", path.display()))
                    .fix("make room in the folder for temporary files, or name another in TMPDIR")
            };
            match std::fs::File::create_new(&path) {
                Ok(file) => {
                    let rights = Self(path.clone());
                    write(file).map_err(fault)?;
                    return Ok(rights);
                }
                // One that an earlier program with this number left behind.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(fault(e)),
            }
        }
    }
}

impl Drop for Rights {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What the system wants to know before it starts the program.
fn list(plan: &Plan, program: &str) -> String {
    let texts = [
        ("CFBundleName", plan.title.as_str()),
        ("CFBundleDisplayName", &plan.title),
        ("CFBundleIdentifier", &plan.id),
        ("CFBundleExecutable", program),
        ("CFBundleIconFile", "icon"),
        ("CFBundleShortVersionString", &plan.version),
        ("CFBundleVersion", &plan.version),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleInfoDictionaryVersion", "6.0"),
        ("LSApplicationCategoryType", "public.app-category.games"),
        ("LSMinimumSystemVersion", "11.0"),
    ];
    let mut out = HEAD.to_owned();
    for (key, text) in texts {
        let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        out += &format!("\t<key>{key}</key>\n\t<string>{text}</string>\n");
    }
    // A program that opens the microphone without a reason is ended. The player reads it when the system asks.
    if VOICE {
        out +=
            "\t<key>NSMicrophoneUsageDescription</key>\n\t<string>Talk to the other players in your room.</string>\n";
    }
    // Without this it is drawn with half of the pixels and enlarged.
    out += "\t<key>NSHighResolutionCapable</key>\n\t<true/>\n";
    out += "\t<key>NSSupportsAutomaticGraphicsSwitching</key>\n\t<true/>\n";
    out + TAIL
}

#[test]
fn a_bundle_has_a_name_that_a_file_can_have() {
    let folder = tempfile::tempdir().unwrap();
    let bundle = Bundle::new(folder.path(), "Cats & Dogs: 1/2").unwrap();
    assert!(bundle.folder.ends_with("Cats & Dogs- 1-2.app") && bundle.files().is_dir());
    let plan = Plan {
        title: "Cats & Dogs".into(),
        id: "local.cats".into(),
        version: "1.2.0".into(),
        icon: crate::picture::Pixels { width: 1, height: 1, rgba: vec![0; 4] },
    };
    let list = list(&plan, "cats");
    assert!(list.contains("<string>Cats &amp; Dogs</string>") && list.contains("<string>1.2.0</string>"));
    // The system ends a program that opens the microphone without saying why.
    #[cfg(all(feature = "voice", feature = "p2p"))]
    assert!(list.contains(
        "<key>NSMicrophoneUsageDescription</key>\n\t<string>Talk to the other players in your room.</string>"
    ));
}

#[test]
fn a_program_without_its_engine_goes_to_nobody() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("ship");
    let name = b"@rpath/libagentengine_shared.dylib";
    let file = |length: u32| [&[0; 20][..], &length.to_le_bytes(), &[0; 8], name].concat();
    std::fs::write(&program, file(name.len() as u32)).unwrap();
    let fault = whole(&program).unwrap_err();
    assert!(fault.fix.contains("`shared` out of what `packaged`"), "{fault}");
    // The same words after the head are only text.
    std::fs::write(&program, file(0)).unwrap();
    whole(&program).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn the_right_to_the_microphone_is_in_the_seal_and_stays_in_the_next_one() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let bundle = Bundle::new(folder.path(), "Talk")?;
    let plan = Plan {
        title: "Talk".into(),
        id: "local.talk".into(),
        version: "1.0.0".into(),
        icon: crate::picture::Pixels { width: 1, height: 1, rgba: vec![0; 4] },
    };
    // Somebody may keep rights of their own beside it, and export twice at once.
    let own = folder.path().join("Talk.entitlements");
    std::fs::write(&own, "mine")?;
    let twin = Bundle::new(folder.path(), "Twin")?;
    std::thread::scope(|scope| {
        let other = scope.spawn(|| twin.finish(&plan, Path::new("/usr/bin/true")));
        bundle.finish(&plan, Path::new("/usr/bin/true")).and(other.join().unwrap())
    })?;
    let codesign = |args: &[&str]| Command::new("codesign").args(args).arg(&bundle.folder).output();
    let has = || -> Result<bool> {
        let shown = codesign(&["-d", "--entitlements", "-", "--xml"])?;
        Ok(String::from_utf8_lossy(&shown.stdout).contains(MICROPHONE))
    };
    assert_eq!(has()?, VOICE);
    // As somebody with an identity signs it for others.
    let again = ["--force", "--sign", "-", "--options", "runtime", "--preserve-metadata=entitlements"];
    assert!(codesign(&again)?.status.success() && codesign(&["--verify", "--strict"])?.status.success());
    assert_eq!(has()?, VOICE);
    // Nothing but the two applications has come.
    assert_eq!((std::fs::read_to_string(own)?.as_str(), std::fs::read_dir(folder.path())?.count()), ("mine", 3));
    let rights = Rights::new()?;
    let file = rights.0.clone();
    assert!(std::fs::read_to_string(&file)?.contains(MICROPHONE));
    drop(rights);
    assert!(!file.exists());
    // A disk that is full in the middle of it.
    let full = Rights::with(|_| Err(std::io::ErrorKind::StorageFull.into())).err().unwrap();
    assert!(full.fix.contains("make room"), "{full}");
    Ok(())
}
