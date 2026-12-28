//! Builds of the games made by `new`. Cargo still builds each game, with the engine and profiles it names.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Cargo sees the registry already on this computer, but keeps what it fetches from Git apart.
pub fn registry(home: &Path) {
    fs::create_dir_all(home).unwrap();
    let real = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let real = real.or_else(|| Some(std::env::home_dir()?.join(".cargo"))).unwrap().join("registry");
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(real, home.join("registry"));
    #[cfg(windows)]
    let _ = std::os::windows::fs::symlink_dir(real, home.join("registry"));
}

pub fn home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("kits/home");
        registry(&home);
        home
    })
}

pub fn build_in(command: &mut Command, lane: &str) {
    command
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_BUILD_BUILD_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join(lane));
    // The copies below are useful only with the very same path to the registry. Even a second link changes it.
    if cfg!(target_os = "macos") && lane.starts_with("new-games") {
        command.env("CARGO_HOME", home());
    }
}

/// Each test makes its own call. Let the first finish before the rest build in its folder: `check` needs cargo
/// twice, and can give the next builds copies straight away instead of waiting behind the other games twice.
pub fn first<T>(mut build: impl FnMut() -> T) -> T {
    static BUILT: OnceLock<()> = OnceLock::new();
    let mut first = None;
    BUILT.get_or_init(|| first = Some(build()));
    first.unwrap_or_else(build)
}

/// A private copy on a disk where the files share their space. Another test can be building here already.
pub fn copy(lane: &str) -> bool {
    fn clone_build(to: &Path) -> std::io::Result<bool> {
        let from = Path::new(env!("CARGO_TARGET_TMPDIR")).join("new-games/debug");
        let lock = fs::File::open(from.join(".cargo-build-lock"))?;
        lock.lock_shared()?;
        let parent = to.parent().unwrap();
        fs::create_dir_all(parent)?;
        let temp = tempfile::tempdir_in(parent)?;
        let profile = temp.path().join("debug");
        fs::create_dir(&profile)?;
        let copied = Command::new("cp").arg("-cRp").arg(from.join("build")).arg(&profile).status()?;
        if copied.success() {
            fs::rename(temp.path(), to)?;
        }
        Ok(copied.success())
    }
    cfg!(target_os = "macos") && clone_build(&Path::new(env!("CARGO_TARGET_TMPDIR")).join(lane)).unwrap_or(false)
}
